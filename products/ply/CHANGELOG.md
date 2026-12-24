# Changelog

All notable changes to plyterm will be documented here. Format adapted from
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); plyterm follows
[semantic versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [3.33.0] — 2026-12-23

### Added

- **A remote window from inside a window.** Opening a window on the mini meant going to a terminal for `ply attach --host mini`, or knowing the palette's `attach mini:work`; ⌘o showed only this computer's sessions. The palette's `remote mini` now opens a new window on `mini` (`remote mini work` on its session `work`), the same `ply attach --host` as from a terminal, each word its own argument and no shell; a host or session that would reach ssh or the new window as an option (`-o…`) or as two words is refused in the window you typed it in, with the reason, before anything starts. `remote` alone opens a picker of hosts: the `[remote] hosts` names first, then the plain `Host` names in `~/.ssh/config` (patterns and `Include` left alone, at most 200 names from the first 256 KiB; the file is only read, no host in it is contacted); type to narrow, and a name in neither list is offered as `connect to <name>`. ⌘o now lists each `[remote] hosts` entry under this computer's sessions, its sessions under its name: asked over ssh through the same bridge a remote window uses (so the remote plyd never restarts or steps aside for it, whatever this ply's release; a test asks a scratch plyd as three releases and checks its pid), each host given 2 seconds, on threads of their own so the picker is up at once and the rows arrive when they do. A host that says it can't be reached shows one dim row (`mini · not reachable`; Enter says why), one that says nothing in time shows nothing, and its ssh is killed and reaped either way. Enter on a remote session opens a window on it. What the hosts said goes when the picker closes; nothing polls. A window opened this way that can't connect stays open and says why, as before. `attach` still works.

### Changed

- **A toast reads like a desktop banner.** The toast was the theme's own colours on its glass, the title in the theme's red or yellow (on GitHub Light a dark yellow nobody could read), and a Claude Code question was cut at 60 characters, so it was more glance than message. It is now a solid card in the theme's blue, darkened until white text on it reads at 7:1 or better (dunst's #285577 where the theme's blue isn't blue), the title bold, the program's words under it and where it came from dimmer below. The title wraps over up to two lines and the words over up to four (200 characters of a command, up from 60), so a message like Claude Code's shows whole, and only past that is it cut with `…`. What happened is a stripe down the toast's left edge, green finished, red failed, yellow wants you, each made to stand out against the card in every built-in theme (a test checks all of them). A toast is at most 52 columns wide; with taller toasts, as many of the newest three show as fit the window, and the line under them counts the rest.

### Fixed

- **A toast's lines no longer run together.** The line breaks between a toast's title, place and command were in no styled span, and the text engine dropped them, so the three lines were drawn as one cut-off row (`claude wants attentionwork · claude · pe`). Every byte of the toast is now in a span, line breaks included, and a test checks that.

## [3.32.0] — 2026-12-19

### Added

- **`--host` on the plain session commands.** A script on the Mac could open a window on the mini's sessions, but not list them, type into one or start a job there: `--host` was refused on everything but `ply attach`. `ply ls`, `send`, `run`, `rename` and `close-pane` now take `--host <host>` (a `[remote] hosts` name or an ssh destination) and ask that computer's plyd, through the same `ssh … ply __bridge` and the same check a remote window uses: `ply ls --host mini --json`, `ply send --host mini work 'make test'`, `ply run work --host mini -- htop`. Each is one ssh, tried once, and says at once what stopped it (`can't reach mini: no plyd running on mini (open ply there once to start it)`). `ply run --host` leaves what it would look up here to the other computer: a bare command is found on its plyd's PATH, `--cwd` must be a full path there (a relative one is refused), and `--keep` is refused, since its wrapper is this computer's ply; with no window on the session it opens a remote one, as `ply run` does here. Every other command still refuses `--host` rather than quietly meaning this computer, now saying which commands take it.

### Changed

- **A remote window needs the same protocol on both computers, not the same release.** The bridge refused any window of another release, so every Ply update had to reach both machines before a remote window worked again, and with two computers updated on different days it was refused most of the time. The bridge now lets in a window whose protocol is the running plyd's, whatever its release, and greets plyd with a `Hello` of plyd's own release and protocol (as plyd publishes them beside its socket), so plyd never sees another release and never steps aside for a remote window: a test attaches a window of another release through the bridge and checks the daemon, the pane and the shell's pid are the same after. A window of another protocol is still refused before plyd hears a word, now naming both sides and which to update: `mini runs ply 3.32.0 (protocol 34) and this computer ply 3.31.0 (protocol 33): update ply here (./klug update), then try again`, or `update ply on mini (./klug update there)`; when the other computer has the update installed but its plyd hasn't moved onto it, it says to type `upgrade` in a ply window on mini. A plyd of another release than the `ply` installed beside it, same protocol, is no longer refused. A 3.31.x bridge on the other computer still asks for the same release until it is updated once. `ply help` says "a ply of the same protocol on both".

### Fixed

- **A remote window waits for a plyd that restarts.** `restart now` on the mini (or a reboot) made a Mac window on it say `no plyd running on mini` and stop, as if nothing would ever come back. A window that was attached now takes that answer as the plyd restarting: it says `waiting for plyd on mini to start again… (no plyd running on mini (open ply there once to start it)); a key tries again now`, tries every half second to every five seconds, and is back on its session as soon as plyd answers. After two minutes without one it stops and says `…; waited 2 minutes for it to start again; close this window and attach again`. Each try is a login that succeeds, so the other computer counts none against this one. A first attach still fails at once.
- **A window that stops reading can't grow plyd's memory.** Each window's connection read the session's broadcast itself, so a window that stopped reading (a laptop asleep or a stalled link behind a remote bridge, a frozen window) held its session's broadcast for as long as it was stuck: 1,024 events of up to 256 KiB, about 256 MiB for one window. Each connection now drains the broadcast into a queue of its own, bounded at 4 MiB of output; a window further behind has the queued output dropped and is sent the screens as they are instead (a fresh layout and every pane's re-render, as on attach), and a pane exiting or the session ending is still told. A window that takes nothing for five minutes is let go (its shells keep running; if it is still there it re-attaches as after any drop), so a dead connection doesn't keep its size counted in the session. A test with a real plyd prints 32 MB into a session with one window stuck: plyd grew 4 MiB, and the stuck window got one re-render instead of the 32 MB; with the bound taken out it grew 32 MiB.

## [3.31.1] — 2026-12-19

### Fixed

- **The `⌘g` hint is laid out in runs, and peek is on its first page.** `p` and `P` were bound and listed, but added at the end of the group, so the hint showed them only on its last page, behind Tab: you pressed `⌘g`, saw neither, and the feature looked missing. The group now reads in runs: find (`f` `g` `/` `[`), another pane (`p/P peek`, `n` last notice), this pane's commands (`k/j`, `y`), the AI (`a/i`, `x`), recall (`r`, `d`), then themes. `p/P peek` is one entry on the first page at every width from 80 columns up. No key changed.

## [3.31.0] — 2026-12-19

### Added

- **A window on another computer's sessions: `ply attach --host <host> [name]`.** Sessions on the Mac mini could only be reached by sitting at it, or by ssh into a shell without ply's tabs, splits or notices. `ply attach --host mini work` (or `attach mini:work` in the palette) now opens a window here on the session `work` of the plyd running there, over ssh (`ssh -T -o BatchMode=yes … mini ply __bridge`): the same panes any window there shows, whose shells keep running when this window closes or the link drops. `<host>` is a name from the new `[remote] hosts` table, or else an ssh destination as `ssh` takes it; a host whose ssh commands don't find `ply` on their PATH takes its full path there (`work = { dest = "work-mac", ply = "~/.local/bin/ply" }`). The title (`mini: ply`) and the tab bar (`mini:work`) say which computer it is. A dropped link (a laptop asleep, a network change) shows `reconnecting to mini…` and comes back on the same panes: it tries every half second, then every five seconds, and after the first minute no more than once a minute, for up to a day; a key pressed in the window, or focusing it, tries at once (at most once a second). Only what looks like the network is tried again: if the other computer refuses this one (`Permission denied`, too many authentication failures) or its host key doesn't verify, the window runs ssh no more and says `ssh refused this machine (…); fix access, then close this window and attach again`, since a try every few seconds for a day would be thousands of failed logins there and could get this computer locked out. What it needs: the same ply release on both computers (a window of another release is refused before the remote plyd hears it, naming both versions: a mismatched window used to make a plyd step aside), ssh that logs in without asking (a key or Tailscale SSH), and plyd already running there (a remote window never starts one: `no plyd running on mini (open ply there once to start it)`). Typed in a terminal, `ply attach --host` says what stopped it there. In a remote window the file finder, ripgrep, ⌘-click on a path, the diff viewer, the AI sidecar and `fix last` say `not available on a remote window`, since each would read this computer's disk for the other one's files; `inspect`, which would ask this computer's plyd, says to run `ply inspect` there; `restart`, `restart now`, `upgrade` and `unlock` are refused with where to do them. Links still open here, and peek works as in any window. Nothing about a local window changes. plyd now writes its release to `version` beside its socket, after a hot-swap too, and removes it when it stops. `--host` on any other command is refused rather than quietly meaning this computer.

## [3.30.0] — 2026-12-19

### Added

- **Peek: look at another pane, and answer it, without leaving yours.** A Claude session in another tab finished or asked something, and seeing what it said meant going to its tab and coming back, losing your place twice. `⌘g p` (`peek` in the palette) now puts that pane over yours, live, about 70 % of the window: a list of the session's other panes first (marked ones first, newest mark first, then the most recently busy; type to narrow), or `⌘g P` (`peek newest`) for the pane with the newest mark at once, or `peek <tab name>`. The title strip says the tab, the program and the directory. The pane keeps its size: one bigger than the peek shows its bottom left, where the prompt is, and says `cropped`; the arrows and `hjkl` scroll and pan, PgUp and PgDn page through its history. Keys go to the peek, not the pane; `i` or Enter opens a one-line field, and Enter there types the line and a Return into that pane alone (`SendInputTo`, never the synchronized tab's other panes); a paste of several lines is refused, saying so. Tab moves to the next pane, `g` goes to the pane for real, Esc closes. While Ply has the keyboard, a peeked pane counts as looked at: its mark and its toast go (`ClientMsg::Peek`, protocol 33). Nothing of a peek is saved or kept after it closes, and it draws the pane through the same row path the pane's own tab does.

### Changed

- **Scrollback is no longer a setting: every pane keeps 10,000 rows.** `[scrollback] lines` set only the window's copy of each pane; plyd, which holds the pane and replays it to the window, always kept 10,000 whatever it said. Ply now keeps 10,000 rows per pane in both, and the setting is gone from the template and `config.example.toml`. A config that still has `[scrollback] lines` loads as before, without a word, and every other setting in it applies; the value itself no longer does anything, so a number above 10,000 (or below) is ignored. Your `config.toml` is not rewritten. A value the old parser refused (a negative number, a word) used to fail the whole file back to the defaults; it is now passed over like the rest.

## [3.29.4] — 2026-12-19

### Fixed

- **A pane squeezed to one column with a wide character in it no longer takes plyd down with every shell.** Resizing a pane to a single column when its screen or scrollback held a CJK character or an emoji sent the re-wrap into a loop that added an empty row each time round, until memory ran out (35 GB before macOS killed it, in a test). plyd re-wraps every pane it holds on a resize, so one narrow split with an emoji anywhere in its history was enough; the window, which re-wraps its own copy, went the same way. A wide character that fits in no row now stands as a blank in that one-column view and comes back when the pane widens.
- **`ply delete` of a live session lets go of it.** Its programs were ended, but plyd kept the session itself until it next restarted: every pane's pty, its 10,000 rows of scrollback and its notices, for each session ever deleted, and a window attached to it was never told and sat on dead panes. The window now hears that the session is gone, and once its programs have exited nothing of it is kept. The same for the sessions "clear all sessions" ends.
- **plyd no longer keeps what it has no use for while it runs for weeks.** A pane that exited left its label behind (saved and sent with every layout for the session's life), as did a float's "go back here"; a label could be set for a pane that doesn't exist, and at any length (now 256 characters); a window attached for weeks kept a note for every pane that ever ran; and a mark ("done", "needs you") on a pane whose exit plyd fell behind on stayed for good. Each now goes with its pane.
- **What a program prints can no longer make plyd hold memory without bound.** Hyperlinks (`OSC 8`): every target printed was kept for the pane's life, so a program printing many distinct links (a log with a URL per line) grew plyd without end. Targets no cell shows any more are now let go, and the table is capped (16,384 targets, 4 MB); a link past the cap prints as plain text, and a cell never points at a different link than the one printed. A link target vte cut short (over 1 KB, or with 13 or more `;` in it) is not taken as a link at all, where before the cut-short address was opened; the same for a working-directory report. Images: plyd doesn't draw them, so it now skips them as they arrive instead of assembling each one; in the window, an image whose last chunk never comes is dropped after five minutes, one transfer is capped at 64 MB and all of them at 128 MB, and an escape sequence over 64 MB is skipped rather than held.
- **Once an hour plyd lets go of what it hasn't used**, riding the timer it already had, so an idle plyd wakes no more often: link targets nothing points at any more, images left unfinished, the notices' rate-limit stamps past their limit, and the marks of panes that are gone. Your scrollback and layouts are not touched.

## [3.29.3] — 2026-12-19

### Fixed

- **A window open for days no longer climbs toward a gigabyte, and a row with an icon, a bold emoji or italic CJK no longer costs CPU on every keystroke.** When a cell held a character its span's font lacked and no font of the same weight and slant had (a Nerd Font icon with plain Iosevka, an emoji in bold, Chinese or a symbol in italic, a codepoint no font has), the text shaper tried every installed font of that style, one after another, and kept each one loaded for good: 10 to 85 MB per style, in each of the window's shaping threads (one per core). On a 10-core Mac that was about 650 MB from one such cell, and every time its row changed it was shaped against them all again (20 to 40 ms). Ply now decides once, the first time it sees a character in a style, which installed font draws it, and names that font for the cell outright: an emoji in a bold span is drawn by the emoji font, a CJK, Arabic or symbol character in italic is drawn upright by the font that has it, still bold in a bold span (it was drawn as an empty box before), and a character no font has shows as `�` instead of a box. The trial runs on a scratch copy that is thrown away afterwards. Measured on a row of such characters across 10 threads: 1.5 GB of heap and 21 ms a reshape before, 8 MB and 0.35 ms after.
- **The window lets go of what it hasn't used for a day.** It kept, for as long as it was open, the shaped rows of every pane it had ever drawn (a tab you haven't opened since keeps them), the GPU copy of every picture once uploaded, its glyph atlas at the largest size it ever grew to, fonts loaded for a character seen once, the file picker's last file list (tens of MB in a big repository, reused for a minute), and toasts and notices nobody looked at. Once an hour it now drops anything of these unused for 24 hours: a pane shown again after a day is reshaped once, a picture uploads again when drawn, and the fonts and glyph atlas are rebuilt once a day with only what the screen shows, at a pause in your typing (a few milliseconds; the shaping threads renew in the background). A picture on a tab you aren't looking at no longer takes GPU memory until it is shown. Your panes' scrollback is not touched.

## [3.29.2] — 2026-12-19

### Fixed

- **A synchronized tab no longer prints mouse and focus reports into the other panes.** With `sync` on, everything the window sent went to every pane of the tab, including the mouse and focus reports one pane's program had asked for: a shell beside a Claude session printed each mouse move as text (`[<35;120;40M`). Reports now go only to the pane they belong to (`SendReport`, protocol 32); what you type still reaches every pane.

### Changed

- **`sync` is switched on from the palette only.** `⌘t y` (and `Ctrl+t s` in the zellij preset) turned synchronized input on with two quick keys, and typing then landed in every pane of the tab without anyone having asked for it. No preset binds a key to it any more: `⌘:` then `sync` turns it on and off. A key of your own in `[keys]` still works.

## [3.29.1] — 2026-12-18

### Fixed

- **`ply daemon stop` and a restart no longer leave `ply run --keep` panes running.** When plyd stopped (`ply daemon stop --force`, `restart now`, SIGTERM), a pane's program got the hangup only if it was the pane's own process: macOS hangs up just that process when a terminal closes. `ply run --keep` runs its command under a small wrapper (`ply __keep`) that catches the hangup to say "press any key", and runs the command as a job of its own, so neither was told: both kept running with no pane, and a launcher's server or watcher went on past every restart. plyd now hangs up each pane's foreground job too as it stops, after the save, as closing a pane always has.

### Added

- **An end-to-end scenario suite for plyd and the `ply` commands** (`crates/ply-daemon/tests/scenarios/`, `docs/TESTING.md`). Fourteen scenarios run the real debug `plyd` and `ply` in a scratch folder, the way Pluck and a window use them: `ply run` (tab, split, `--at`, `--keep`, `--new`, `--cwd`, `--title`, `--tab-title`, `--json`) and what `ply ls --json` then says, `close-pane`, `focus-pane`, a run's tab going back to where the window was, a pane started before any window taking the window's size (the program's own `stty size`, after attach, a resize and a split), which notices a window is sent and which are held back, `ply daemon stop` leaving no process, and a hot-swap keeping what `ply ls` lists. A stand-in window takes the window's side over the socket; nothing opens a window or reaches the desktop, the Keychain or your own Ply, and a process plyd leaves behind fails the scenario. Part of `cargo test`, about 4 seconds. From now on every bug you report gets a scenario that fails before its fix.

## [3.29.0] — 2026-12-16

### Added

- **`ply ls --json` says which window you were in last: `focused_at` on each session.** A launcher that opens a tab for you (Pluck's Debug, Run, Test, make) could only name a fixed session, so its tab came up in a window of its own instead of the Ply window you were working in. Each session now carries `focused_at`, the unix milliseconds of the last time a window showing it gained the keyboard focus (0 with no window on it, or none focused since plyd started); the highest is the window you were in, and it stays so while another app (Pluck's panel) has the focus. Stamps are strictly increasing across the daemon, so two focus changes in one millisecond still order. Protocol 31.

### Fixed

- **A tab `ply run --tab` opened goes back to the tab you were on when it closes.** Closing a tab put each window on the tab beside it (or the last one), so a Debug or Run tab Pluck opened and then closed left you on a neighbour, not where you had been. Now a tab `ply run --tab` added to a session that already existed remembers, per window, the tab that window was on; when that tab closes (its program ends, `ply close-pane`, or you close it) a window still looking at it goes back there, if it is still open. Tabs you open yourself close as before.

## [3.28.1] — 2026-12-14

### Fixed

- **A toast stays until you are done with it.** With Claude Code in several tabs, toasts went unread: a fourth notice pushed the oldest out, and one Esc — pressed often in Claude Code and vim — took every toast down at once. Now every toast is kept (one per pane) until Esc, a click on it, or a visit to its tab. One Esc takes the newest toast only; the newest three show and the line under them counts the rest ("+2 more · Esc dismiss"), and a click on that line still takes them all. Going to other tabs, leaving Ply and coming back, more notices, or the program getting busy again (a "went quiet" toast says the pane needed you then; work resuming doesn't mean you saw it) leave it up.
- **No toast about the tab you are on.** plyd holds back a notice for a pane a focused window has on screen, but pane by pane: a pane of the tab you were on behind a zoom, in a stack or in a hidden float counted as unseen, and its toast named the tab in front of you; a notice crossing a tab switch on the wire did the same. The window now drops any notice about a pane of the tab it shows while it has the keyboard, drops one that waited while Ply was in the background if you come back to its tab, and arriving on a tab takes all of that tab's toasts, not just those of the panes on screen.

## [3.28.0] — 2026-12-11

### Added

- **`config.example.toml`, beside your `config.toml`, lists every option.** The only list was the starter a fresh install wrote (about a quarter of the options) and a README block that had fallen behind, so an option added later was nowhere you would look. Ply now has one template with every option it reads as a commented line at its default with a few words, `[ai]` and its providers included. The window writes it as `config.example.toml` at start and the installer on install and upgrade, only when it differs; your `config.toml` is never rewritten for it. A fresh install's `config.toml` is the same template. `ply config-template [--example]` prints it. A test fails when the parser takes a key the template does not name.

### Changed

- A fresh install's starter keeps `preset = "dracula"` as its one live line (the built-in default is the ply theme); every other line it used to set was a default and is now commented, with the same effect.
- The installer never replaces a `config.toml` that is a symlink.

## [3.27.0] — 2026-12-11

### Added

- **Ply shows a notice itself: a toast in the window.** A finished-task notice depended on a macOS banner, and on this Mac the banner did not reliably appear even after Plyterm was allowed to send notifications. Now the window that has the keyboard draws the notice in its top-right corner, over the panes: the tab and what happened ("signals went quiet", "signals failed (exit 2)"), where ("work · signals · pane 1") and what ran ("claude · ran 4m 12s"), up to three stacked, coloured as the tab marks are. It stays until Esc (one press clears them all and is not sent to the pane, so dismissing never interrupts the program in front of you), until you go to its pane, or until you click it, which goes there. Esc keeps its meaning first in copy mode, the search, the palette, help, a question or a pending key group. `[notify] toast = "stay"` is the default; a number is seconds (`toast = 8`); `"off"` for none. With Plyterm in the background the macOS banner is still tried and the toast waits for you in the window; in front, only the toast shows.
- **`⌘g n` goes to the last notice's pane**; pressed again it walks back through the last ten. Palette: `last notice`.
- The starter config a fresh install writes lists every `[notify]` key as a commented line with its default.

### Changed

- `[notify] desktop = false` turns off only the macOS / notify-send banner; toasts follow `toast`.

## [3.26.1] — 2026-12-11

### Fixed

- **Homebrew's download display left the pane writing over old lines.** Homebrew 7 saves and restores autowrap around its progress frames (`CSI ? 7 s` … `CSI ? 7 r`, xterm's XTSAVE / XTRESTORE). Ply took the restore for DECSTBM: a scroll region from row 7 and the cursor sent to the top-left, so everything after it (brew's own lines, sudo's `Password:`) was written from the top of the pane over what was there, and the region stayed. Both are now what they are: the listed DEC private modes are saved, and restored through the same path as `h` / `l`; a reattaching window gets the saved values too. A pane already affected is cleared by `reset` or `printf '\033[r'`.
- **Other marked control sequences no longer run as their unmarked twin.** `CSI ? … m` was applied as colours and bold, `CSI ? … S` scrolled, `CSI $ r` reset the scroll region, `CSI SP @` / `SP A` inserted characters and moved the cursor, `CSI # P` deleted characters, and `CSI ? c` / `< c` answered as device attributes. They are ignored now. `CSI ! p` (soft reset) is implemented, and `CSI = c` answers as xterm does.

## [3.26.0] — 2026-12-11

### Added

- **A tab that was busy and went quiet is reported.** Finished-task notices only knew a shell command ending at its prompt; a program that stays in the pane (Claude Code between turns, a REPL running a job) said nothing when it stopped. Now a pane running a program that printed for at least `[notify] min_seconds` (10) and then prints nothing for `[notify] quiet_seconds` (new, 5; 0 turns it off) marks its tab and puts up "signals went quiet", with "claude · ran 4m 12s". What a program prints within a second of a key you sent it is not work, so typing never triggers it; a command the prompt marks report is not reported twice; at most one per pane on the desktop every 30 seconds. It is a guess from the outside: a build silent for a while mid-way looks quiet too.

### Changed

- **macOS: banners are Plyterm's own.** They were posted with `osascript`, which Notification Center files under Script Editor, an app macOS silently dropped them for: the notice ran and nothing showed. A window running from Plyterm.app now posts through the UserNotifications framework: the banner carries Plyterm's name and icon, the first one asks for permission, they are switched in System Settings › Notifications › Plyterm, a newer notice from a pane replaces its older banner, a banner shows while Plyterm is in front on another tab, and clicking one goes to its pane. A window outside the app, a refusal or a failure falls back to `osascript` as before.
- **A banner leads with the tab.** "signals finished", "signals failed (exit 2)", "signals wants attention", "signals went quiet"; then "work · signals · pane 1" and what ran and for how long.
- Protocol 30 (`NoticeKind::Quiet`): open windows restart onto this build.

### Fixed

- A notice raised while no window was open used up the pane's rate-limit slot, so the first one after a window opened could be dropped.

## [3.25.1] — 2026-12-11

### Changed

- The hint row only shows keys you can press. The first page of bare topic
  words (`move  jump  select …`) is gone; page 1 is keys.
- Copy mode's hint assumes vim: the motions are left off, and the row is one
  line at 80 columns (`d diff  c undiff  t trash  y,⏎ yank  q leave
  v,V,⌃v select`). `?` and `ply keys` still list every key.
- Arrow keys that repeat `h/j/k/l`, and the standard Mac keys (font size,
  fullscreen), are left off the row. The ⌘ row is 6 pages at 80 columns
  (was 8) and 3 at 120 (was 6).
- A wide window no longer gets one giant row: a page holds at most what a
  120-column window shows.

## [3.25.0] — 2026-12-11

### Added

- **`ply keys [--json|--tsv] [query]` prints every key of your keymap.** The keys were only in the `⌘?` help, inside a window, so nothing outside Ply could search them and Pluck's search over every product's keys had no Ply to read. Now `ply keys` prints the same rows the help lists, from the same keymap the window loads (the preset plus your `[keys]` changes, then copy mode, the search and the two confirms): `keys  what  (topic)` a line, or with `--json` / `--tsv` the shape every klugutils product exports (`{"schema":1,"product":"ply","keys":[{"keys","what","topic","section"}]}`; TSV with a header and four fields a row). The topic is the help's group (`panes  cmd+p`, `copy mode  cmd+g [`), or `Type` / `Shared` / `other`. A query keeps the rows holding every word, as the help's filter does (`ply keys copy yank`); when none match it exits 1, and an unknown option exits 2. It only reads the config and prints: no window, no Dock icon, nothing asked of plyd, and its stderr carries problems only, not log lines.

## [3.24.0] — 2026-12-11

### Changed

- **The key hint is one row, and you drill down from topics to keys.** The which-key sheet packed every key of a level into columns, as many rows as it took: holding ⌘ was eighteen rows of forty chords at 80 columns, and copy mode (`⌘g [`) seven to twenty rows of sentences cut off mid-word, with keys too wide for their column pushing the rest out of line. Nothing in it could be read at a glance, and finding the key for something meant reading all of it. Now the hint is one row at any width, never wrapped, never cutting an entry: `key word` each (`d/s split →/↓`, `h/j/k/l,←/↓/↑/→ resize`, `[/] prev/next tab`), prefixes spelled `+resize` as Kludge spells them. A level whose keys fit shows them all, with the way out (`Esc back`) on the right. One that doesn't shows its index first — the groups and the names of its topics (holding ⌘: `p +panes  t +tabs  s +sessions  g +go  pane  move  tab  find  ai  window  help`; copy mode: `move  jump  select  leave  file`) — and each further page is topics' keys under their names; the row ends with `… Tab more (1/4)  ? all keys`. `Tab` turns the page and `⇧Tab` turns back, wherever the level leaves them free (the move mode binds `Tab`, so there `⇧Tab` turns forward; a passthrough mode such as zellij's locked takes neither). With ⌘ held, `⌘.` turns the page (⌘Tab is the app switcher); `⌘.` alone still opens and holds the hint, and once ⌘ is let go `Tab` pages it and `Esc` closes it. `?` from a group, copy mode or the held ⌘ hint opens the full list on that level's own keys (copy mode's from copy mode, `go`'s from `⌘g`) with the filter empty, so "what key does X" is answered by typing X. Bindings from `[keys]` appear in the topic of what they do (an action with no topic under `other`) and a key you rebound shows what you made it. No key does anything different: a test holds every binding of both presets to the table from before. `which_key_delay_ms` works as before. `ply hint [chord…] --width N` prints every page of the hint after those keys (`ply hint cmd+g '['`), for scripts and for checking a keymap. Copy mode's help rows for the cursor keys are split (`h/j/k/l`, the arrows, `J/K`) so each says one thing.
### Fixed

- **macOS: a window started through `~/.local/bin/ply` is Plyterm again, with its icon.** macOS takes a process's app from the path it was started by, not from the file that path leads to, and since 3.20.0 `~/.local/bin/ply` is a link into `Plyterm.app`. A window started through the link had `~/.local/bin` as its app: no bundle id, and a folder for an icon in the Dock and the ⌘Tab switcher. Every window that moved onto a new build after an install did exactly that (it re-executes itself by the path it was started from, and a window from before 3.20.0 was started from `~/.local/bin/ply`), and so did `ply -f` and a `ply attach` run by Pluck, a script or a key; only `open -a Plyterm` (the Dock, Spotlight, the installer's relaunch, `ply` typed in a terminal) was right. Now a window launch re-executes itself once, first thing, through the app's own path when it was started through a link into an app: same pid, arguments and environment, so a window following plyd keeps its session, size and place. Commands (`ply ls`, `ply run`, `ply focus-pane`, …) are untouched and never become an app. A window open now gets its icon back with this update, whether it follows plyd onto the new build or the installer opens it again.

## [3.23.0] — 2026-12-09

### Added

- **`ply run --tab --tab-title T` names the new tab.** A launcher could label a pane (`--title`) but not the tab it opened, so Pluck's debug tabs showed as `Tab 1`, `Tab 2` in the tab bar and the sidebar however many projects were being debugged, and nothing said which was which. Now `--tab-title "debug: shop"` names the tab as the tab-rename key would (the tab bar, the sidebar and `ply ls --json`'s tab `name` show it). It is for a new tab only (`--split … --tab-title` is refused: a split goes into a tab that already has its name). The `ply` command names the tab right after the run, through the same request the GUI's rename uses, so neither plyd nor the protocol changed. If Ply cannot name the tab, the run still succeeds and the reason is printed on stderr.
- **`ply inspect` and `probe keys`: what a pane's terminal thinks, and what your keys send, without a relaunch.** When typed text drew over a prompt or a space went missing, the only way to see Ply's side was to relaunch with `PLY_DUMP_PTY` and wait for it to happen again; the evidence was gone by then. Now `inspect` in the palette (or `ply inspect [<pane id>] [--session S]` from another tab or terminal) reads the pane's terminal in plyd and in every window showing it, and lays them side by side: size, cursor and pending wrap, the saved cursor, every mode that changes what keys send or where text lands, both kitty keyboard stacks, a held synchronized update, the charset and scroll region, and the cells of the cursor row and the prompt row with their code points and widths. A difference between plyd and a window is flagged. It reads only, prints no scrollback and no other rows, and is never logged; from the palette it goes to the clipboard. `probe keys` shows the next keys in the band instead of sending them: the key, the modifiers Ply saw, the bytes it would send (`ESC SP`, `NUL`, `CSI 32;3u`) and the encoding; Esc ends it, as do 12 keys or 15 s without one. Both are in the user guide under "If the prompt looks wrong".

### Changed

- **Option+Space types a space.** It sent `ESC SP`, as xterm does, which zsh's emacs keymap runs as expand-history: nothing is inserted, so with Option still down from a window manager's Option leader, `rm -rf` ran as `rm-rf`. Now Option+Space and Option+Shift+Space send a plain space unless the program has turned on the kitty keyboard protocol, which still gets `CSI 32;3u`. Ctrl+Space (NUL) and every other Option key are unchanged. `[keys] option_space = "escape"` brings back `ESC SP`.
- **Protocol 29** (`InspectPane`, `PaneState`, `InspectReplica`, `ReplicaState`). The installer's in-place swap moves plyd and windows follow it, as with every protocol change.

### Fixed

- **Text that reaches the last column wraps as it does in xterm.** After a character landed in the last column, any escape sequence at all, even a colour change, pulled the cursor back onto that column, so "text to the edge, a colour, the next character" drew that character over the edge instead of starting the next row; and from that position Backspace went to the last column (xterm: the one before), `CSI n D` one column short, and erase-to-end and erase-characters erased nothing. A prompt, right prompt or ruler that reaches the last column then left Ply's cursor a column or a row away from where the shell put it, and what you typed was drawn in the wrong place. Now colour, mode and report sequences and save/restore cursor keep the pending wrap; moves and edits end it counting from the last column, as xterm does; a line feed from there keeps the column; the cursor is drawn on the last column; and a cursor position report never says one past it.
- **A full reset (`ESC c`) resets the scroll region.** A region left by a program that died outlived it, and since every attach and resync starts with a reset and only sends a region that isn't the full screen, a window could keep a region plyd no longer had and scroll only part of the screen.
- **A window rebuilt from plyd's screen lands where plyd is.** The re-render sent on attach, on resync after a window fell behind, and across an in-place daemon upgrade dropped the pending wrap, the saved cursor (`ESC 7`), all but the top of the kitty keyboard stack (and the alternate screen's stack when not on it), and any synchronized update still being held; the window then went somewhere else on the next character, restore or pop. All of it is carried now.
- **plyd releases a stalled synchronized update.** A program that began a synchronized update and stalled left plyd's copy of the screen holding the frame until more output came: windows drew it after a second, but an attach or resync showed the screen without it, and a finished-command mark inside it waited. plyd now releases it after the same second, on its own.

## [3.22.0] — 2026-12-06

### Fixed

- **Copy mode has vim's motions, with or without a selection.** Before, copy mode (`⌘g [`) knew eight moves (`h j k l`, `0 $`, `g G`, the page keys) and the same eight after `v`: no word motions, so extending a selection meant crawling a cell at a time with `l`, and keys a vim hand reaches for did something else or nothing. Every key was lowercased, so `V` toggled the `v` selection off again instead of selecting lines, `L` and `H` moved one cell instead of to the view's bottom and top, and `W B E ^ { } o q` and counts did nothing. Now the same table serves before and after `v`, and with a selection up the cursor is the end that moves: `w b e` and `W B E` (across soft-wrapped lines and line breaks; `中文` is one word), `0 ^ $` on the logical line (`$` stops at the last character, not the edge), `gg G`, `H M L`, `{ }`, half and full pages, and counts (`3j`, `2w`); `v` characters, `V` whole lines, `Ctrl+v` a block, the same key again drops it and another reshapes it keeping its ends; `o` swaps the ends; `y` or Enter copies and leaves; Esc drops the selection, then leaves; `q` leaves. The view follows the cursor through the scrollback whichever end moves. A yank no longer puts a space inside every wide character (`中文` came out `中 文`, from the mouse too) and a line the terminal soft-wrapped comes out as the one line it was. `⌘?` and the which-key sheet list every copy-mode key, grouped, from the one table the keys are read against, and the help finds them by `copy`, `select`, `visual`, `line`, `word`, `yank`, `page`, `top`, `bottom`; `search` finds the note that copy mode has no `/` of its own (`q`, then `⌘g /`).

## [3.21.0] — 2026-12-06

### Changed

- **The `⌘?` help starts with what you can type, and says only what the keys really do.** Before, the palette (`⌘:` / `⌘;`) and the commands it takes were nowhere in the help, so you could use Ply for months without knowing you can type `split`, `tab 3` or `theme nord`; and half of the help was eight hand-written lists that had drifted from the keymap (`⌘p` was still "splits" though it is the panes group). Now the help is the one layout every klugutils product shares, built from the live keymap each time it opens: **Type** first (the palette with every command it takes, the file / ripgrep / session / history / directory / theme finders, this help's own filter), then **Shared keys** in the wording every product uses (help, palette, focus, resize, go to tab 1-9, next / previous tab, fullscreen, close, quit), then **Ply keys**: the other ⌘ chords and each group as its own category (`panes  cmd+p`, `go  cmd+g`, `resize  cmd+p r`, copy mode, search). Chords are spelled the way keymap files spell them (`cmd+h/j/k/l`, `cmd+1-9`), and a long list of chords wraps between chords instead of being cut off. The hand-written lists are gone. The fuzzy search is as before and also matches a group's name (`panes split`); Esc now clears a search before it closes the help. The AI sidecar's keymap reference is the same text. The copy-mode and search sheets spell their keys the same way (`h/j/k/l, left/down/up/right`).

## [3.20.0] — 2026-12-06

### Fixed

- **macOS permissions are granted once and stay granted.** Everything in a pane is plyd's child, so macOS asks for a permission (Screen Recording, Automation, Accessibility, Camera, …) on behalf of the process responsible for plyd. That was whatever started it, for as long as it ran: the first window (or the terminal that ran `ply`), often gone for weeks. And `Plyterm.app` was a shell script signed `com.dhishumb.plyterm` that exec'd `~/.local/bin/ply`, signed `ply`, beside a bare `plyd`: System Settings showed Plyterm, ply or plyd switched on, and the process that asked matched none of them, so the prompt kept coming back. Now `Plyterm.app` is the real app: ply, plyd and ply-ai live in `Contents/MacOS`, `~/.local/bin/{ply,plyd,ply-ai}` are links into it (as Pluck's and Ermine's are), every code object in it carries one designated requirement (the signing certificate and any of its three identifiers), and the window starts plyd responsible for itself, so programs in panes ask as Plyterm, and a grant made once matches every later build. plyd and ply-ai keep their signing identifiers, so the session state's Keychain item still trusts plyd with no prompt. Each install builds the app, renames it into place and keeps the one it replaced as `.Plyterm.app.prev` (put back if the new plyd can't read the state's key); the first one keeps the bare binaries as `~/.local/bin/.<bin>.prev`. A running plyd swaps onto the app's in place as before, every shell kept; its panes ask as Plyterm from its next restart (`restart now`, or the next login), because a running process keeps whoever is responsible for it. Plyterm is new to macOS once: grant it what your panes ask for, and remove the old Plyterm, ply and plyd entries with − (or `tccutil reset All com.dhishumb.plyterm`, which touches only Plyterm). `PLY_NO_APP=1` installs bare binaries; `PLY_SKIP_MACAPP` no longer applies. The app's icon is shown again (its Info.plist named a file that wasn't there). `scripts/test-app.sh` checks the installer and the app in scratch HOMEs.

## [3.19.0] — 2026-12-06

### Added

- **Ply tells you when something finishes where you aren't looking.** Before, the only signal was the bell: a 120 ms flash of the whole window's edge and an optional beep, from whichever pane rang, gone at once, and nothing at all from a session no window was on. A command finishing in another tab or session was silent; the shell integration's prompt marks were parsed but nothing came of a command ending, and programs' own notifications (`OSC 9`, `OSC 777`, `OSC 99`, how Claude Code says it is waiting) were dropped. Now plyd notices, for every pane of every session, attached or not, and a pane you aren't looking at (another tab, another session, or Ply's window in the background) gets:
  - **A mark** on its tab: green ✓ for a command that exited 0, red ✗ for one that didn't, yellow • for the bell or a program's notification. It shows on the tab in the tab bar (`tab_bar = "top"` / `"bottom"`), on the tab's row in the ⌘t / ⌘s sidebar, and as a count on the session's row ("✗ 2✓"); the corner badge counts every mark in every session, whatever the tab bar, so a hidden bar still tells you. Looking at the pane clears it: its tab, its session, or Ply coming back to the front. Marks survive an in-place daemon upgrade.
  - **A desktop notification** for a command that ran at least `[notify] min_seconds` (10): "✓ cargo test (3m 12s)" or "✗ cargo test — exit 1 (3m 12s)", over "work · tab 2 · pane 1". The bell and programs' notifications go up whatever they took ("• Claude Code" and its own words), at most once per pane every 10 seconds. One window puts it up however many are open. macOS uses `osascript` (Notification Center files it under Script Editor, and may ask once whether Script Editor may notify); Linux uses `notify-send` when it is installed. At most six a minute, never blocking the window; without a notifier there are only the marks.
  - `[notify]` (`enabled`, `min_seconds`, `desktop`, `sound`) and `notify on` / `notify off` in the palette, which saves it. A command running across an in-place upgrade still reports its whole time.

### Changed

- **Protocol 28** (`WindowFocus`, `Marks`, `Notice`). As with every protocol change, a window and a daemon of different protocols don't talk: the installer's in-place swap moves plyd, and windows follow it to the new build as before.
- **The tab bar places tabs by column.** A tab name cut with `…` (or a mark) put every later tab's pill two cells off its label, because pills were placed by byte.

### Known limitations

- A full-screen program that sends none of these (vim, a TUI that never rings) gives nothing when it goes quiet; only shells with the integration give command marks.

## [3.18.2] — 2026-12-05

### Fixed

- **One line between panes, never two.** Every pane drew its own frame just outside its cells, and panes sit with no gap between them, so each shared edge got two lines side by side: a band twice as thick, and with focus the accent on the *unfocused* pane's side of it and the muted line on the focused one's (an editor painting its own background then covered part of the accent with its edge cells). Round the outside, the frame sat a padding's width (4 pt) inside the window's edge, beside the window manager's or macOS's own: another doubled line, on the left and right. Tiled panes now get dividers instead: one line on each boundary, exactly as thick as the old one, on whole pixels at any scale, running through the padding to the window's edge, and nothing along the window's edges. The dividers along the focused pane's sides are in the accent colour, as far as each side goes (in a 2x2 grid you can see which of the two panes along a long line has focus), the rest muted. With two panes the one divider is the same either way, so where the focused pane's side meets the window's edge a short accent bracket, two rows long, turns from the divider along the edge into the focused pane (not along a top or bottom tab strip's hairline, which is already a line there). One pane, or a zoomed one, still draws no lines; floating panes keep their frame; the bell's flash is unchanged.
- **No strip of window background down the sides behind an editor.** A program that paints its own background (an editor's colour scheme) painted its cells opaque, while the 4 pt side padding stayed the window's translucent background: with `bg_opacity` below 1 that was a band of blurred desktop down each side, which read as a border. The background of the grid's first and last columns now runs on through the side padding to the window's edges; selections and search matches stay in their cells.

## [3.18.1] — 2026-12-05

### Fixed

- **One pane, one border.** A tab showing a single pane drew the accent border round it whenever the window had the keyboard. Under a window manager that outlines the focused window (Tatami, on Linux and on macOS) that made two lines a padding's width apart, which read as a doubled border, and with nothing else in the tab Ply's line told you nothing. A lone tiled pane, zoomed ones included, now draws no border, focused or not; two or more panes, or a pane beside a visible float, keep the accent and muted lines as before, and floating panes keep theirs. The bell's visual flash is unchanged: it was always its own frame on the window's edges, so it still shows with one pane (`[bell] visual` now says "flash a border round the window", which is what it did).

## [3.18.0] — 2026-12-05

### Changed

- **Ply's folder is always `~/.klugutils/data/ply`.** Ply used it only once it existed and fell back to `~/.ply` otherwise, which left machines half in one folder and half in the other. Now ply, plyd and ply-ai never look at `~/.ply` to decide where their files are (`PLY_STATE_DIR`, `XDG_DATA_HOME`, `PLY_CONFIG` and `XDG_RUNTIME_DIR` still come first); on a Mac whose `~/.ply` was never moved they start on the new, empty folder and say once, on the terminal and in plyd's log, `ply: your files are still in <the old folder>; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.`. The pre-1.2 move of `~/.pyre` to `~/.ply` at start is gone.
- **`install.sh --migrate` has ended.** It refuses at once, changing nothing, and says `ply: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.` Every other mode refuses the same way, changing nothing, while `~/.ply` is a real folder (a symlink to the new one, as the move left it, is fine) and `~/.klugutils/data/ply` is missing (`PLY_STATE_DIR` and `XDG_DATA_HOME` unset): that folder was never moved, and this build would not read it. `scripts/test-migrate.sh` checks the refusals in a scratch HOME in seconds, with no build; `scripts/test-adopt-old.sh` loses its two `--migrate` cases.

### Fixed

- **Closing a tab from the sidebar leaves the sidebar up.** ⌘t `x` (Ctrl+t `x` in the zellij preset) closed the highlighted tab and the sidebar with it, so closing several tabs meant ⌘t again for each; Backspace already kept it up. Every close now does: the highlight moves to the tab that took the closed one's place (the one before it, when it was the last, rather than on to the next session's first tab), so `x x x` closes three tabs, a busy one still after `y`, and Esc closes the sidebar. Each close waits until the sidebar has seen the last one gone and knows what runs in the tab that slid into its place, so a held or typed-ahead `x` never closes a running program without asking. Closing this window's only tab works as before: a fresh tab takes its place and the sidebar closes. The other tab keys (new, rename, move, go to a tab) are unchanged.

## [3.17.1] — 2026-12-03

### Fixed

- **Linux: Tatami's key opens Ply again.** A bare `ply` whose output goes to a pipe or a file is taken for a script's and refused (exit 2, "no window opened from a script"), and Tatami starts every program with its output going to its log file, so `"alt+shift+enter" = "exec-and-forget ply-main"` opened nothing; it took a `>/dev/null 2>&1` on the line (dwm's children write to the console, which passes). Tatami now marks what its keys start with that program's own pid (`TATAMI_LAUNCH_PID`), and a bare `ply` that finds its own pid there, or its parent's (a wrapper that did not `exec` it), opens its window. Everything started from that program inherits a pid that is not its own: a shell in a terminal Tatami opened, an agent in it, a script in a Ply pane are still refused, and Ply takes the mark out of its environment first thing, so its panes never see it. The `>/dev/null 2>&1` workaround keeps working.

## [3.17.0] — 2026-12-03

### Fixed

- **Saved sessions that are locked say so, in every window.** When plyd starts without being able to read the key for its saved state (a restart done outside klug, a locked keychain or keyring), it runs with the store locked: saved sessions are not listed and nothing is saved. Nothing said so, and it looked as if every session was gone (work Mac, 2026-12-02). Every window now shows a band: "Saved sessions are locked, not lost. Nothing is being saved", with the way to open them; the sidebar, `ply ls` and `ply attach` say the same. The window asks plyd for the store's state every 2 seconds and redraws only when it changes.
- **`unlock` in the palette opens them.** It is `ply store unlock` from the window: it may raise the keychain's or keyring's own prompt, waits at most 120 seconds for it, and says what happened. When the store opens, the band goes and the saved sessions and tabs come back, with their saved screens, also in a window that was already open.
- **`restart now` checks the key first.** It has the installed plyd read the key (`plyd --check-key`) before it stops anything, and refuses with "not restarted, nothing stopped" when it can't; `restart anyway` forces it.
- **Nothing saved is lost while locked.** A session started under a saved session's name while the store was locked, and then ended, no longer deletes the saved one; a locked plyd never writes over saved state.
- **Linux: a dismissed keyring prompt is not "no key".** It said to run `ply store recover`, which was false, and a refused write could leave a key file behind. It now says the keyring didn't give the key. The band names the key Super+: off macOS.

### Changed

- **The installer says plainly, to klug, when a running plyd must restart.** A plyd too old to switch to a new build in place (older than 2.0.0, or already running a build older than the last install) made `--migrate` refuse with exit 1 and a sentence telling you to run `--upgrade` by hand, type `restart now`, then `--migrate`. Done that way, outside klug, the new build never got klug's Keychain grant and came up `state: locked`, as if every session were gone (a work Mac, 2026-12-02). `--migrate` now waits instead, exit 75 with nothing changed, as Linux's `--upgrade` already did, and both print one `klug-signal: ply-restart-needed pid=… shells=… why=…` line that klug reads to explain the restart, ask, and do it itself. Under klug the prose no longer points at the bare installer. With `KLUG_PLY_RESTART=1`, `--upgrade` touches nothing running: it has the new plyd read the session state's key and prints `klug-signal: ply-key-ok`, or puts the previous build back and prints `klug-signal: ply-key-unreadable`, so klug stops the daemon only once the new build is known to open the sessions.

## [3.16.2] — 2026-12-02

### Fixed

- **Linux (X11): the fullscreen key goes by what is on screen.** Ermine, Pluck and Tatami now take a fullscreen window out of fullscreen when a new window opens over it. Ply never noticed: winit keeps its own record of whether the window is fullscreen and never checks it against the X server, so the first ctrl+super+f afterwards changed nothing and it took a second press. The key now asks the X server what the window really is, with a 250 ms bound (past it, winit's word as before), and one press always toggles what you see. macOS and Wayland are unchanged.
- **A fullscreen window stays fullscreen when plyd is upgraded in place.** The window that re-executes itself on the new `ply` now comes back fullscreen, in the same kind on macOS (native or overlay), and leaving fullscreen takes it back to the tile, or the size and place, it had before. Only a window that had the keyboard comes back fullscreen, since going fullscreen can move the keyboard. A window someone else had taken out of fullscreen comes back out. The first upgrade from 3.16.1 cannot carry it; the next one does.

## [3.16.1] — 2026-11-27

### Fixed

- **`exit` in a session's last shell closes its window.** When the only
  pane of a session's only tab exited (`exit`, Ctrl-D, the command a
  `ply run --new` started finishing, or closing that pane), plyd kept
  the dead pane in the tab, as it has since tabs came in. The window
  lost its prompt and stayed open, empty and taking keys nowhere; `ply
  ls` went on listing the session, and attaching to it again showed the
  same dead pane. plyd now ends a session once nothing in it runs: it
  drops it from memory and tells every window on it, which closes at
  once, and attaching to that name starts a new session. Its saved
  layout is deleted from disk 10 seconds later, and not at all if plyd
  has begun stopping by then or is killed first: at a logout, a reboot
  or a service stop the shells and plyd die in one sweep, in no set
  order, and shells that go first must not take every saved session
  with them. Those sessions come back on the next start as before, and
  a window closed that way keeps its place in `open_windows`, so macOS
  reopens it on its session. The last shell of one tab while others
  remain closes just that tab, as before, and closing the only tab by
  hand still replaces it with a fresh shell.

## [3.16.0] — 2026-11-25

### Fixed

- **Linux: plyd never puts up the keyring's unlock dialog.** With the
  login keyring locked, plyd's start read (and the write of a new key)
  made GNOME Keyring raise gcr-prompter, which grabs the whole keyboard
  and pointer, once per start from a background daemon. plyd now first
  reads whether the default collection is locked, which never prompts,
  and asks nothing while it is locked or not answering: it uses the 0600
  key file when there is one, else runs without persistence and says
  `ply store unlock`; it never stores a key anywhere then. With no
  default keyring (making one is a dialog too) the key goes to the 0600
  file, as it did before, without asking. After one
  call that failed or did not answer it asks nothing more until `ply
  store unlock`, the one command that asks.
- **SIGTERM always ends plyd.** The clean-shutdown save had no deadline:
  a save stuck behind a lock, or a `ply store` call waiting on a dialog,
  kept a daemon alive that was asked to go. It now exits within 5 s of
  the signal either way, after the save when that finishes in time.
- **Linux: a password prompt no longer types into the shell.** Each
  time a prompt that grabs the keyboard (GNOME Keyring's gcr-prompter)
  let go of it, the window was handed a press of every key still down:
  the Return that closed the prompt arrived in the shell as an empty
  command, twice per prompt, and a key held while a prompt kept
  re-taking its grab was typed once per grab. Those presses are made up
  by winit when the window gets focus back and belong to the other
  window; they are dropped now. Losing focus also lets go of anything
  ply thought was held (modifiers, a drag, a button an app was told is
  down), since the release goes to whoever has the keyboard.
- **Linux: the window's events are no longer read by the GPU driver.**
  Mesa's Vulkan driver waits for its own present events on the X
  connection the surface was made on, in a thread of its own, and while
  it waits it reads whatever arrives, key presses and resizes included.
  On the window's connection that can leave an event queued with the
  window asleep, which is the likeliest reading of what a 2.1.0 window
  did on 2026-11-25: letters showed up late, and after dwm gave a tiled
  window back the whole monitor it kept drawing at its old width until
  the next resize, minutes later. That could not be reproduced without
  the real GPU driver, so the cause is inferred from Mesa's source, not
  shown by a run. The Vulkan surface now has an X connection of its
  own (and falls back to the shared one if that fails).
- **A window drawing at the wrong size puts itself right.** Whatever
  the cause, the window compares its size with the surface's on focus,
  after a frame the driver calls suboptimal, and every 5 seconds, and
  redraws at its real size when they differ.

### Added

- **`ply window heal`: a wedged window can be set right from outside
  it.** The window on 2026-11-25 stayed at the wrong size and deaf to
  keys until something resized it, and nothing outside the window could
  make it look again short of killing it. `ply window heal [session]`,
  run from another terminal, an ssh login or a text console, tells the
  window(s) on that session (every window without one) to configure its
  surface at its real size even if it believes it already is, let go of
  any key it thinks is held, leave any key mode and redraw. `--reopen`
  closes the window instead and prints the `ply attach` that opens a new
  one. Neither talks to plyd or ever signals it, so they work while the
  daemon is busy and every shell keeps running. Each pid in the
  open-windows record is checked to still be a ply window of yours
  before it is signalled, since a gone window's pid can be anything now.
  A window from before this release has no heal in it and closes, as
  `--reopen` would; its shells survive.

## [3.15.0] — 2026-11-25

The sidebar acts on the row you highlighted, and a session can be
deleted from it.

### Fixed

- **The sidebar's keys act on the highlighted row, not the tab you are
  in.** The sidebar let you move a highlight over any tab, but its keys
  ignored it: `x` closed the tab the window was on, and `r` renamed that
  tab in an editor in the middle of the window. A running Claude session
  was closed this way while its user was closing a different tab from
  the list. Now, while the sidebar is up, the `close tab`, `rename tab`
  and `move tab` actions apply to the highlighted row, whichever key
  the keymap gives them (the zellij preset's `tab` mode included).
  Command+t opens with the highlight on the current tab, so Command+t
  then `x` at speed still closes the current tab; Command+x and
  Command+w outside the sidebar are unchanged.

### Added

- **Close, rename and move from the sidebar, any session.** `x` and
  Backspace both close the highlighted row: a tab closes, in this
  session or another one, running or only saved; on a session's row
  they delete the session (below). A tab with a program running asks
  first at the foot, `Close tab 3 klugutils? claude is running · y
  close · any other key cancels`, and only `y` closes it; a tab at a
  prompt closes at once, so the everyday close of an empty tab stays
  one key. Another session's only tab is refused ("that is its only
  tab; delete the session instead"), so a close never removes a
  session by the back door. `r` renames the highlighted tab or session
  in its own row: the old name seeded, Enter saves, Esc cancels, and a
  refusal (a session name already taken) shows at the foot with the
  field still open. No editor opens in the middle of the window from
  the sidebar any more; renaming a pane (Command+r) still uses it, a
  pane having no row. `H` / `L` move the highlighted tab within this
  window's session. Reaching another session's tabs takes two new
  messages, `RenameWindowIn` and `CloseWindowIn`, so the protocol is
  now 27; installing hot-swaps plyd in place and shells keep running.
- **Each tab row says what runs in it.** The focused pane's program
  (`claude`, `ssh`, `zsh`) sits dim at the right of every tab row, and
  a session that is only saved says `saved`. An unnamed tab used to be a
  bare number, which is how one tab got taken for another. The names
  and the busy state stay live while the sidebar is up.
- **`[window] fullscreen = "overlay"`.** Control+Command+f made a
  Space of its own, with only black behind a see-through window.
  `"overlay"` covers the whole screen, menu bar included, in the Space
  you are in, so the desktop still shows through; it has no slide
  animation and no Space to swipe to. `"native"`, the default, is the
  old behaviour, and Linux ignores the key.

### Changed

- **The foot says what will happen, to what.** It listed the whole key
  group, seventeen lines for tabs, none naming a target. It is now at
  most three lines about the highlighted row: what it is (`tab 3
  klugutils · claude`), the keys that work on it (`Enter go · r rename
  · x close · H L move`; another session's tab has no move, a session
  says `x delete`), and the keys that don't depend on it (`/ search ·
  n new tab · 1-9 go to tab`). While a question or an edit field is up
  the foot is that one prompt. The other letters keep working and stay
  in the help overlay.
- **A quieter highlight, and "current" looks different from
  "selected".** The highlighted row was a full accent bar and the
  current tab a full accent pill, so on one row they merged and on two
  rows they competed. The highlight is now the accent mixed a fifth
  into the panel with the row's normal text and a thin accent bar at
  its left edge; the current tab is accent bold text with a `●`. Only
  the sidebar changed; the finder, palette and help keep their bar.
- **The sidebar floats.** It was a full-height column down the left
  edge, a second, differently coloured layer over the window that read
  as nearly opaque. It is now a panel inset a cell from the top left,
  with rounded corners and a hairline edge, as tall and as wide as what
  it lists (24 to 40 columns; past the window's height the list
  scrolls and the foot stays). It is the terminal's own glass: its
  background colour at the window's opacity, with the window's own
  background left out from under it so the two don't add up.

- **Backspace in the sessions sidebar deletes a session.** Closing a
  session took `ply delete <name>` from a shell; the window had no way
  to do it. Now Command+s, highlight the session's row and press
  Backspace (or forward Delete): the foot of the sidebar asks
  `Delete work? 2 shells will be killed · y delete · any other key
  cancel`, and only `y` deletes. Enter does not, because Enter is the
  jump key and gets pressed by reflex; Esc and every other key keep the
  session. A session that is only saved, not running, goes the same
  way, and the question says its saved layout will be removed. The row
  leaves the list and the highlight moves to the next session. It is
  the same delete `ply delete` does. The sidebar refuses this window's
  own session ("that is this window's session; switch away first") and
  a session another window is on, because deleting one kills the shells
  under every window on it and leaves those windows on a session that
  no longer exists. `x` asks the same question (on a tab row both keys
  close that tab instead), and while searching Backspace still edits
  the search.

## [3.14.3] — 2026-11-25

A window that died while attaching no longer keeps the session small.

### Fixed

- **A session stays the size of its live window.** plyd sizes a session
  to the smallest window on it, and counted a window from the moment it
  asked to attach. If that window was gone before plyd's answer reached
  it (killed, or closed by an update a moment after it reconnected), the
  connection ended on a failed write and nothing took its size out
  again. `ply ls` then said `claude-dev (2 clients, sized to the smallest
  (214×52))` with one window open, the terminal drew on half the window,
  and closing windows did not help: only a daemon restart forgot it. Now
  the size is dropped however the connection ends. Installing this
  version restarts the daemon in place, which also clears a session that
  is stuck small today.

## [3.14.2] — 2026-11-24

After a restart, each window comes back on its own session.

### Fixed

- **Two windows no longer open on one session after a restart.** macOS
  reopens every Plyterm window when you log back in, each one a bare
  `ply` in the same second, and a bare `ply` opened the last session you
  used whatever was already on it. So both windows attached to the same
  session (`ply ls`: `claude-dev (2 clients, sized to the smallest
  (214×52))`), the big window drew the terminal on half the screen,
  because plyd sizes a shared session to its smallest window, and the
  other sessions stayed closed. Now a bare `ply` opens the last session
  only when no window is on it. Otherwise it opens a session that had a
  window when the Mac went down and has none now, most recent first;
  else the most recently used session with no window; else a new one
  (`default`, else `default-2`, …), never half of a shared one. Windows
  starting together take turns (a lock beside plyd's socket,
  `run/attach.lock`, held from asking plyd what is open until plyd has
  counted the attach), so two can't both find the same session free.
  Which sessions had a window is kept in `open_windows` in ply's folder
  (0600): a window writes its line when it attaches and removes it when
  you close it or quit it; a logout, restart or shutdown (told apart by
  the quit's Apple Event), a kill, or `restart now` leaves it.
  `ply attach <name>` and `$PLY_SESSION` attach where they say, window
  or not, so sharing a session on purpose still works; a window
  following its daemon onto a new build stays on its session the same
  way.

## [3.14.1] — 2026-11-24

A window never stays on an older build than its daemon.

### Changed

- **Windows follow the daemon.** plyd switches builds in place (same
  pid, every shell kept), but the window is a process of its own and
  stayed on the build it was started from: fine while the protocol
  matched, and "lost plyd — quit and reopen plyterm" the first time it
  didn't. From this release, a window that reconnects to its daemon and
  finds another build (a different release, or a new `ply` installed
  where the window was started from) re-executes itself in place on the
  installed `ply`: same pid, same session, the same size and place on
  the screen, the focused pane and keyboard focus kept, and a notice
  saying it followed. It asks the new binary `--version` first and only
  goes if that is the daemon's release; a missing, broken or mismatched
  binary leaves the window up, attached, saying why. It tries each
  daemon build at most once, carried across the exec, so it can't loop.
  A daemon that refuses a window's protocol now names its release in the
  refusal (`incompatible protocol: … (plyd 3.14.1)`), so a later window
  can follow a daemon it can no longer talk to.
- **The installer relaunches the windows too old to follow (Linux).**
  After plyd switches in place, each window still running the replaced
  `ply` (it shows as `(deleted)` in `/proc`) that is older than 3.14.1
  gets a replacement: started on that window's own display and
  `XAUTHORITY` (its environment, read from `/proc/<pid>/environ`),
  attached to its session (`ply -f`, as the desktop entry runs it),
  detached from the installer (`setsid`). Only once the new window is
  attached is the old one asked to quit (SIGTERM; plyd is never
  signalled), so the installer's output, in a shell of that window, is
  never cut off. A 3.14.1 window is given a few seconds to follow by
  itself first. With no display to start one on, the installer says
  which windows to reopen, as before. `PLY_NO_RELAUNCH=1` skips it.
- **No double relaunch (macOS).** When the daemon switched and the
  `ply` installed before was 3.14.1 or later, the installer leaves the
  window to follow by itself instead of quitting it and opening the app
  again. An older window is relaunched as before.

## [3.14.0] — 2026-11-24

Linux, so plyterm runs on the klugutils Linux box as it does on the Mac.

### Added

- **The primary selection (X11).** A mouse selection was copied to the
  clipboard only, so a middle click in another X program pasted
  whatever was selected before, and a middle click in plyterm did
  nothing. A selection is now also the primary selection, and a middle
  click that the pane doesn't take (no mouse mode in the program, or
  Shift held) pastes the primary selection, bracketed when the program
  asked for that, as every X terminal does.
- **An OpenGL fallback.** The window needed a Vulkan driver on Linux and
  closed with "no compatible adapter" without one (an old GPU, a VM, a
  bare X server). It now tries OpenGL before giving up, says so in its
  log, and takes the RGBA surface format where that is all the driver
  offers. `WGPU_BACKEND=gl` picks OpenGL on purpose.
- **A desktop entry.** On Linux the installer puts `plyterm.desktop` (and
  the icon) in `~/.local/share`, so app launchers list Plyterm. It runs
  the installed `ply -f`: a launcher's output is often a file or a pipe,
  which a bare `ply` takes for a script.

### Changed

- **Linux upgrades switch the daemon in place.** On Linux, `install.sh
  --upgrade` installed the binaries and never touched the running plyd:
  the hot-swap and the window relaunch were macOS-only, and the check
  for "the daemon runs the installed binary" read `ps -o comm=`, which on
  Linux is only the name, so it never matched. The next window then met
  an old daemon. The installer now reads `/proc/<pid>/exe` (which says
  `(deleted)` once the file was replaced) and swaps a running daemon in
  place on Linux too: same pid, every shell kept. The windows are left
  open (a window manager's key or a launcher opened them, not the
  installer) and it says which to reopen. `--migrate` uses the same
  check, so it no longer moves the folder past a daemon it can't see.
  Hashes use `sha256sum` where there is no `shasum` (Arch).
- **A 2.x daemon is taken over.** Proven on scratch from a 2.1.0 plyd
  (`scripts/test-adopt-old.sh`): `--upgrade` and `--migrate` swap it in
  place, the shells live, and its plaintext `state.redb` becomes the
  encrypted `state.db` with the key in the Secret Service. A copy of
  `state.redb` is kept aside during the switch and put back if the
  installer switches back, so the old build gets its layouts back
  instead of a tab per shell; it goes once the new build is kept.
- **A daemon that can't switch in place waits (Linux).** One older than
  2.0.0, one still running a build older than the last install, or
  several: `--upgrade` and `--migrate` install nothing, stop nothing,
  say how many shells it holds and how to restart it when ready, and
  exit 75, which klug reports as waiting. On macOS the install goes
  ahead and holds the window back, as before. `PLY_NO_RELAUNCH=1`
  installs anyway.
- **Secret Service writes time out.** Storing a new state key waited
  for as long as gnome-keyring took; a locked collection waits on its
  unlock prompt, and plyd writes the key at start, where on a hot-swap
  every adopted shell waits behind it. After 5 s it now gives up with
  "the Secret Service didn't answer" and runs without persistence (the
  installer then switches back), and writes no key file: the file is
  only for a machine with no Secret Service at all.

## [3.13.0] — 2026-11-24

### Changed

- **One session picker: the sidebar.** Cmd+o opened a picker in the
  middle of the window listing every session and tab, while Cmd+s (and
  Cmd+t) already opened the same tree as a sidebar down the left edge.
  Two pickers for one job; the left one stays. The `sessions` action
  (Cmd+o, the palette's `sessions`, the zellij preset's Ctrl+o then `w`)
  now opens the sidebar on the sessions group with the search already
  started: type, Enter goes there, one Esc closes it. It opens whatever
  `[window] tab_bar` says. `⌘s o`, the centre picker's second door, is
  gone; the sessions group keeps `m` and `!`. What only the centre
  picker did goes with it: Tab to list a session's panes and jump to
  one, rename and delete on a highlighted row, and new-session-from-the-
  query. `new <name>` and `rename session <name>` in the palette, `⌘t r`,
  Cmd+r and `ply delete <name>` do those. `move pane to` (`⌘s m`,
  `⌘p m`) keeps its centred list of sessions and tabs: it asks where a
  pane goes, not where you go.
- **No title bar by default.** `[window] decorations` now defaults to
  `false`: a tiler places the window, and the transparent title bar left
  a band of nothing above the panes. `decorations = true` brings it
  back exactly as it was, traffic-lights band included; Cmd+b still
  toggles it. A fresh install's starter config says `false` too.
- **No padding above and below the grid.** `[window] padding` (default
  4) is now the sides only; the new `padding_y` (default 0, clamped
  0..64 like `padding`) is the top and bottom. Row 0 starts at the
  window's top edge and the bottom keeps only what is left of a row.
  The pane border, drawn outside the cells, would have fallen off the
  window at the top; it is drawn on the pane's own first pixel row
  there instead, so panes are still told apart without giving up a row.
  A config reload that changes either padding resizes the shells too
  (it changed the grid without telling them).

### Added

- **`ply ls` says when a session is sized to its smallest window.** With
  two windows on one session the panes run at the smaller one's size in
  each direction (tmux's rule), and the bigger window shows empty space
  past them with nothing to say why. The line now reads `(2 clients,
  sized to the smallest (120×40))`. Behaviour is unchanged.
  `SessionInfo` carries the grid (protocol 26).

### Security

- **`url` 2.5.9** (with `form_urlencoded` 1.2.3), for RUSTSEC-2026-0592
  (a stack overflow in `Url::origin()` on nested `blob:` URLs), so the
  release audit passes again.

## [3.12.0] — 2026-11-20

### Added

- **Ply's folder can live in `~/.klugutils/data/ply`, and
  `install.sh --migrate` moves it there without ending a shell.** Every
  klugutils product is moving its files under one root so that one
  `klug migrate` / `klug update` can look after all of them. Ply now
  asks the shared `klug-paths` crate where its folder is: the new one
  once it exists, else `~/.ply` as before, so a Mac that hasn't migrated
  works unchanged. The state, the socket (`run/sock`), `config.toml`,
  the shell integration, the AI hand-offs, `last_session` and the AI
  history all follow it; `PLY_STATE_DIR`, `PLY_CONFIG` and the `XDG_*`
  variables still come first, exactly as before. `--migrate` builds
  first, refuses when the state's key isn't filed under the plain
  `db-key` account (a `PLY_STATE_DIR` or `XDG_DATA_HOME` store), renames
  the folder while plyd runs (one rename on one filesystem, so every
  open file stays valid), leaves `~/.ply` as a symlink to it for the
  shells already running (they hold `~/.ply` paths), installs, and
  hot-swaps plyd as `--upgrade` does. It then checks the state opens
  with its key, the socket answers and every shell from before is
  alive; any failure puts the folder, the binaries and the daemon back
  and exits 1. Run again, it is `--upgrade`.
- **`ply daemon shells [--before <unix secs>] [--json]`** lists the
  live panes and when each one's process started, and `ply ls --json`
  gives every pane's `started` (protocol 25). The start time comes from
  the OS, so a hot-swap doesn't reset it. klug removes the `~/.ply`
  symlink only once no shell from before the migrate (its time is in
  `migrated-at`) is left.
- **`plyd --key-account [dir]`** says which Keychain account (and which
  store) the state's key is filed under, without reading or creating
  anything. The migrate asks it before moving the folder.

### Changed

- **The Keychain account rule is klug-paths'.** The state's key is
  `db-key` for the real `~/.ply` and for the real
  `~/.klugutils/data/ply` (the symlink resolves to the same folder), and
  only when neither `PLY_STATE_DIR` nor `KLUG_HOME` is set; any other
  folder keeps the same `db-key-<hash>` it always had. The real home is
  still the password database's, never `$HOME`.
- **The recovery recipient** is read from `DHISHUMB_RECOVERY_PUB`, then
  `~/.klugutils/recovery.pub` once it exists, then
  `~/.config/dhishumb/recovery.pub` as before. A debug build still reads
  only `PLY_TEST_RECOVERY_PUB`.
- **The installer takes `SIGN_IDENTITY`, `APP_DIR`, `BIN_DIR` and
  `KLUG_SCRATCH`.** It signs with `klugutils-codesign` when that
  identity exists, else as before (`pyre-codesign`, `ply-codesign`;
  `PLY_CODESIGN_CERT` still wins). Plyterm.app goes to `/Applications`
  when it is writable, else `~/Applications`. `KLUG_SCRATCH=1` is an
  install into a scratch HOME: ad-hoc signing, no certificate made,
  nothing in `/Applications`, no window ended or opened, and only a
  daemon running the scratch `plyd` is swapped.
  `scripts/test-migrate.sh` runs `--migrate` that way, against a
  scratch plyd with a shell in it: the shell survives, the two
  injected failures (`KLUG_MIGRATE_FAIL_AFTER=rename|install`) put
  everything back, and a cold start opens the state from the new folder.

## [3.11.1] — 2026-11-20

### Changed

- **Builds no longer print Cargo's future-incompatibility notice.** It
  named two dependencies that can't move yet: `proc-macro-error2`
  (age 0.12 drops it but brings crypto-bigint 0.5.5, a timing advisory
  the audit gate refuses, so age stays on 0.11) and `block` (gone only
  from wgpu 29, a renderer upgrade planned for after the feature
  freeze). `.cargo/config.toml` turns the notice off and says to turn
  it back on once both have moved.

## [3.11.0] — 2026-11-19

### Added

- **`⌘t` and `⌘s` open a searchable tab sidebar.** With the bar
  hidden, pausing on either group put a card at the bottom listing the
  session's tabs on one line, on top of the which-key sheet: fine for
  seeing where you are, no help for finding a tab among many, and
  silent about every other session. Now a sidebar opens down the left
  edge instead, with the ⌘o picker's tree — every session and its
  tabs, this window's in the accent. The group's letters act exactly
  as before (`⌘t n`, `⌘t 3`, `⌘s o`), and its which-key keys are
  listed at the sidebar's foot; on top of them `j` / `k` or the arrows
  move a highlight (starting on the current tab for `⌘t`, the current
  session for `⌘s`), Enter jumps there, and `/` searches with the ⌘o
  matcher — Enter takes the highlighted match, `Esc` stops searching
  and a second `Esc` closes. It lays over the terminal, so nothing
  resizes, and the popup after a tab switch is unchanged. In the
  zellij preset's tab mode, where `j` / `k` and the arrows already
  switch tabs, they keep doing that and the highlight follows.

### Changed

- **`[window] tab_bar` defaults to `"sidebar"`**, the new setting
  above. `"hidden"` is the bottom card over the which-key sheet exactly
  as it was, for comparing the two; the change applies on save.

## [3.10.1] — 2026-11-19

### Fixed

- **Command history records again after a daemon upgrade.** A shell
  started before 3.7.0 doesn't send its command line, so plyd reads the
  command off the screen, from where the prompt's input begins. With
  powerlevel10k, only a shell's first prompt marks that spot, and an
  in-place daemon upgrade rebuilds each terminal from its screen alone,
  so the mark was lost. Every long-lived shell then recorded nothing:
  `⌘g r` and `⌘g d` stayed empty. Now the first key you type at a
  prompt marks where its input starts (the window's automatic replies
  to the shell don't count), so these shells start recording again from
  their next command.
- **Building is quiet again.** Removed the unused dependencies that the
  new Cargo reports, so the only warning left comes from third-party
  libraries (`block` via wgpu, `proc-macro-error2` via age).

## [3.10.0] — 2026-11-18

### Changed

- **The tab bar is hidden by default again.** 3.9.0 made the bottom
  strip the default, which read "at the bottom" as the strip when what
  was wanted was the popup: an empty terminal, with the session and its
  tabs coming up bottom-centre when you switch or press `⌘t` / `⌘s`.
  `[window] tab_bar = "bottom"` or `"top"` keeps an always-on strip.

## [3.9.0] — 2026-11-18

### Changed

- **The tab bar sits on the bottom edge by default.** 3.8.0 hid it,
  which left the tabs out of sight between switches. The bottom edge keeps
  them visible, away from the prompt at the top, and clickable.
  `[window] tab_bar = "hidden"` still gives the whole window to the
  terminal with the popup, and `"top"` is the old place.

## [3.8.0] — 2026-11-18

### Changed

- **The tab bar is hidden by default; the screen is just the
  terminal.** The strip across the top — session, tabs, mode and
  status chips, the focused pane's title — was always on, a row of
  chrome you look past all day for something you check a few times an
  hour. `[window] tab_bar` now says where it goes: `"hidden"` (the new
  default), `"bottom"`, or `"top"`, which is the old look exactly. It
  applies on save, the grid gaining or giving back the strip's rows.
  With the bar hidden, what only it said comes up when it matters, in
  the which-key sheet's dress: a card bottom-centre names the session
  and its tabs, the active one on the accent, for a second and a half
  after you move — `⌘]`, `⌘1`, a new or closed tab, another session,
  the palette's `tab 3` — and for as long as the `⌘t` or `⌘s` sheet
  is up, sitting on top of it. A change nobody typed for (attaching,
  a daemon hot-swap reconnecting) leaves the screen alone. Daemon
  refusals and the staged diff file show in the same card, and a mode
  that holds the keys until Esc (resize, move, zellij's locked) gets a
  badge in the bottom-right corner, as does SYNC, since every key then
  goes to every pane. With `"bottom"` the strip sits on the bottom
  edge, the which-key sheet and the `:` palette open above it so its
  tabs stay clickable. Either way the grid stays clear of the traffic
  lights, and their band still drags the window.

### Fixed

- **`⌘g r` and `⌘g d` were empty for every shell that was already
  running.** History is recorded from the command line the shell
  reports when a command starts (`OSC 133 C;cmdline_url=`), which only
  the 3.7.0 `ply.zsh` sends. An upgrade hot-swaps the daemon and keeps
  your shells, and a shell reads `ply.zsh` once at startup, so the
  long-lived shells — the ones you run most in — went on sending a
  bare `C` and recorded nothing until restarted. For a bare `C` the
  daemon now reads the command off the screen: the line just above
  the output, from where the prompt's input began. Three things made
  that less simple than it sounds, each from a real zsh with
  powerlevel10k: its transient prompt redraws the accepted line onto
  the prompt's first row, above the input mark; it rebuilds `PROMPT`
  after `ply.zsh` adds the input mark, so only a shell's first prompt
  has one (later prompts go by its position); and a right prompt left
  on the line is cut off. A multi-line command is skipped rather than
  recorded as its last line. Shells started under 3.7.0 still report
  the exact line and don't need any of this. `⌘g x` benefits too: it
  now names the failed command for those shells instead of "not
  reported by the shell".

## [3.7.0] — 2026-11-17

### Added

- **`⌘g r` finds a command you ran; `⌘g d` jumps to a directory.**
  Searching history meant fzf's `Ctrl-R` over one shell's plaintext
  `~/.zhistory`, which knows nothing of the other panes, and jumping
  to a directory meant zoxide's picker, broot or yazi, each with its
  own view. The daemon already parses every pane's output, prompt
  marks included, so it now keeps the history itself: each command a
  pane runs to completion, with where it ran, its exit status, when
  and in which session, for panes no window is showing too. It goes
  into the encrypted state with the layouts on the 5-second save
  (never per command, never with the scrollback), 50 000 commands
  kept. A command typed with a leading space is never recorded.
  `⌘g r` (`history`) lists commands newest first, one row per distinct
  line, a failure's status in red; Enter types the command at the
  focused pane's prompt and `⇧Enter` runs it. `⌘g d` (`dirs`) ranks
  the directories those commands ran in or `cd`'d to by zoxide's
  frecency, skipping ones that are gone; Enter `cd`s the pane there.
  Both type only into a shell sitting at its prompt by its own marks,
  so a pick can't land in vim or a running command; otherwise they say
  why and type nothing. `[shell] history = false` records nothing.
  `clear history` in the palette forgets it; `clear all sessions`
  doesn't, since the commands aren't the panes. `ply store export`
  carries it; an import with `--replace` takes the export's history,
  one into a state with no sessions merges it. Protocol 24: the
  installer's in-place daemon swap brings it, shells keep running.

## [3.6.0] — 2026-11-17

### Security

- **SQLCipher 4.20, for a SQLite CVE.** The encrypted state is a
  SQLCipher database, and the bundled SQLCipher 4.19 carried SQLite
  3.53.4, which has CVE-2026-119375 (RUSTSEC-2026-0502, medium).
  rusqlite 0.43 brings SQLCipher 4.20 with SQLite 3.54.1. The file
  format is unchanged, and the installer's key check opens your
  existing state with the new build before anything is swapped, so a
  build that couldn't read it would never be installed.

### Added

- **`⌘g x` fixes the last command.** Correcting a typo'd or failed
  command meant `thefuck`, which costs every zsh ~180 ms at startup
  and guesses from rules, or copying the error into the AI sidecar by
  hand. ply already knows the command's exit status and output from
  the prompt marks, so `⌘g x` (`fix last` in the palette) opens a
  sidecar below with the command line, its exit status, cwd and the
  last 200 lines of its output, and asks for the corrected command in
  one code block; `/paste` types it into the pane, `/run` runs it. It
  refuses with a toast when the pane has no shell integration, a
  command is still running, or the last command succeeded. For this
  the zsh integration now reports the command line on its output mark
  (`OSC 133;C;cmdline_url=…`, kitty's spelling, percent-encoded with
  no subprocess); terminals that don't know the parameter ignore it.
  New shells pick it up; open ones keep the old hooks until restarted.
  `ply-ai` gained `--ask` / `PLY_AI_ASK`, a first question sent
  without waiting for you to type one.

### Fixed

- **`copy output` keeps the first line.** zsh runs its `preexec` hook
  after the line editor's newline, so the output mark lands at the
  start of the first output row, and the copy started a row below it:
  a one-line error came back empty. The output now starts on the
  mark's row when the mark opened it.

## [3.5.1] — 2026-11-11

### Fixed

- **The installer relaunches a window that started its own daemon.**
  After a cold start, the window that started plyd is plyd's parent,
  and so an ancestor of every shell in a pane. macOS `pgrep` and
  `pkill` leave out their caller's ancestors, so an install run inside
  plyterm found no window, swapped the daemon and never relaunched
  the window: it stayed on the old build until you quit it yourself.
  The installer now counts and closes ancestor windows too, the way it
  already found the daemon.

## [3.5.0] — 2026-11-11

### Added

- **`ply run` can build a fixed layout.** `--split` took only `right`
  and `down`, always at half, so a launcher that has to start a program
  first and then put its debugger beside it, on the left, at two
  thirds of the width, had no way to say so. `--split left` and
  `--split up` now put the new pane before the one it splits, and
  `--size N%` gives the new pane that share. dwm tiling, the default,
  puts every new pane in dwm order and ignores where it was asked to
  go, so `--tab --tiling manual` opens a tab that keeps splits where
  `--split` puts them (`--tiling master` forces dwm instead), whatever
  `[layout] tiling` says. Pluck's debug tab is built this way.

### Fixed

- **`ply run --new --tab` makes a session holding just the command.**
  A session `ply run` had to create came with a shell as its first tab,
  and the command opened in a second one, so every fresh session started
  with a shell nobody asked for. The command is now the session's only
  tab. With `--split`, the shell is still made, since there has to be a
  pane to split.

- **A session opened while the state is locked no longer erases its
  saved tabs.** When plyd starts cold and the keychain won't hand it the
  key without asking, it runs locked, and the window's last session
  can't be read, so it comes up as one new tab. Once `ply store unlock`
  opened the state, the next save wrote that one tab over the session's
  real layout: every saved tab, split and screen of it was gone, with
  the only copy in a backup. Such a session now saves nothing until the
  state opens, and then its saved tabs come back ahead of the new one:
  fresh shells in their saved folders, their old screens, their names.
  The new tab keeps its shell and the focus.

## [3.4.1] — 2026-11-09

### Security

- **A test daemon never seals to your recovery key.** Ply's tests run
  debug builds of plyd, each with a throwaway state key. Their HOME was
  already cleared, so none found `~/.config/dhishumb/recovery.pub`. But
  one started from a shell with `DHISHUMB_RECOVERY_PUB` set would still
  have sealed its throwaway key to your real recovery recipient. That
  leaked nothing, since only the public half is ever on the machine, but
  it put stray blobs sealed to your key into scratch dirs. A debug build
  now reads neither the variable nor the file, only
  `PLY_TEST_RECOVERY_PUB`, the same way it already keeps keys out of
  the real keychain. Release builds are unchanged.

## [3.4.0] — 2026-11-09

### Added

- **`ply ls --json` says which panes float.** Each pane has a
  `floating` field. `ply run --at` refuses to split a floating pane. A
  launcher offering split targets used to find that out only from the
  refusal, and then had to fall back to a new tab. Now it can leave
  those panes out up front. Protocol 22.

## [3.3.0] — 2026-11-09

### Added

- **`ply run --split right|down --at <pane id> [--at-title T]`.**
  `--split` always split the session's focused pane, so a launcher
  couldn't put a command beside the pane where the project was already
  running. It had to land wherever you happened to be. `--at` names the
  pane to split beside, in whichever tab holds it; without `--cwd` the
  command starts in that pane's directory. As with `focus-pane`, the
  pane must exist, be in the session given, and carry the `--at-title`
  label if one is given. Otherwise the run is refused and nothing is
  created. A floating pane is refused, as before. The tab becomes the
  active one, the new pane takes the focus, and the windows come
  forward, as with any `ply run`. Protocol 21.

## [3.2.2] — 2026-11-09

### Fixed

- **Copy mode reaches the scrollback.** `⌘g [` put the cursor on the
  screen and kept it there: `k` stopped at the top line, `g` went to
  the top of the screen, and the only way through a long log was the
  mouse wheel. The cursor now moves through the whole scrollback, and
  the view scrolls to follow it. `Ctrl+u`/`Ctrl+d` move half a page,
  `Ctrl+b`/`Ctrl+f` and `PgUp`/`PgDn` a whole page, and `g` goes to the
  oldest line. A selection can span more than one screen, and `y`
  copies all of it, including the lines scrolled out of view. `G` was
  matched after lowercasing, so it went to the top like `g`; it now
  goes to the bottom. Leaving copy mode returns to the live screen.

## [3.2.1] — 2026-11-06

### Fixed

- **A bare `ply` from a script doesn't open a window.** A script or an
  agent that ran `ply` to see its usage got a full Ply window on your
  last session instead, and one more every time it ran. These windows
  show nothing new and just pile up. With its output going to a pipe, a
  file or a socket, and no terminal on its input, a bare `ply` now
  prints the help and exits 2. Typing `ply` in a terminal and launching
  Plyterm from the Dock still open a window. `ply attach <name>` still
  opens one from a script, and so does `PLY_FOREGROUND=1`.

## [3.2.0] — 2026-11-06

### Added

- **`ply focus-pane <id> [--session S] [--title T] [--no-window] [--json]`.**
  A launcher could start a command with `ply run` and close it with
  `ply close-pane`, but it couldn't get back to one already running.
  The choices were to start it a second time, or `ply send` keystrokes
  into whatever had focus. `focus-pane` makes the pane's tab active,
  gives the pane the focus in every window on its session, and raises
  those windows. When no window is open on that session, it opens one
  there, as `ply run` does. `--session` and `--title` are checked the
  way `close-pane` checks them: a mismatch changes nothing and exits 1
  with the reason.

## [3.1.0] — 2026-11-06

### Added

- **Fullscreen, `⌃⌘f`.** There was no way to take the window
  fullscreen: `fullscreen` in the palette was another name for pane
  zoom (`⌘z`), and no chord did it. `⌃⌘f`, the macOS shortcut, and
  `fullscreen` in the palette now toggle the window's own fullscreen
  Space, as the green button does. A keymap of your own that bound
  `fullscreen` to mean zoom should say `zoom`.

### Changed

- **The session picker is names, not a summary.** Every row carried
  pane and tab counts, "· active", "· attached" and the title of every
  pane, and a query matched those titles too. In a session of agent
  panes, that meant a screen of near-identical lines like
  "✳ Terminal crash", and typing a letter matched them, so the one tab
  name you came for was hard to find. The picker now lists every
  session and every tab, by name only. A query matches session and tab
  names. Pane titles are searched only after Tab shows a session's
  panes. Typing a session's name lists its tabs. Letters must still
  come in order, so "klugde" used to find nothing; when a query finds
  nothing, the picker now tries it with each pair of neighbouring
  letters swapped.

## [3.0.4] — 2026-11-05

### Fixed

- **A build that fails the key check isn't left installed.** When the
  new plyd couldn't read the state key before a swap, 3.0.3 kept the
  daemon on the old build but left the new binaries in place, so the
  next `ply` command would have the old daemon swap itself onto them
  without the check. The previous build's three binaries are now put
  back (and the daemon is no longer counted as stale), so what is
  installed is what runs; run the installer again where you can answer
  the keychain prompt.

## [3.0.3] — 2026-11-05

### Fixed

- **An upgrade can't take a running session out of a known-good
  state.** 3.0.1's swap came up locked and flattened every tab, because
  the layout lived only in the state it couldn't open. Now:
  - each session's layout crosses the swap in the handoff manifest, so
    even a new image that can't open the state rebuilds every tab,
    split and name as it was;
  - the installer has the new `plyd --check-key` read the key in the
    foreground before swapping (the one keychain prompt a new build
    needs), and leaves the daemon on the old build if it can't;
  - after the swap, a state that isn't open makes the installer put the
    previous build back and swap the daemon onto it;
  - the first time a new version opens the state it keeps an encrypted
    copy, `state.db.pre-<version>`; the newest two are kept.
- **A pane opened while the state was locked stays in its tab** when the
  saved layout is put back, split beside the pane it shares that tab
  with, instead of getting a tab of its own at the end.

## [3.0.2] — 2026-11-05

### Fixed

- **An upgrade no longer locks the state.** A self-signed build is a new
  binary to the keychain every time (its partition is its cdhash), so
  after 3.0.1's install the swapped-in daemon couldn't read the key
  without a prompt, ran with persistence off, and adopted every pane
  into a tab of its own, having no layout to read. The old image now
  hands the key to the new one across the exec, in a pipe named by
  `--key-fd`, so a hot-swap never asks the keychain. A cold start after
  an install still does: `ply store unlock` once, Always Allow.
- **A locked hot-swap gives the layout back.** Sessions adopted while
  the state was locked no longer save their one-tab-per-pane stopgap
  over the real layout, and when the state opens (`ply store unlock`,
  `recover`) the saved tabs and splits are put back on the live panes.
- **`ply store unlock` on an open state** still asks the keychain once,
  so the build that was handed the key can read it at the next cold
  start.

## [3.0.1] — 2026-11-05

### Security

- **A new signing identity's key is usable by codesign only.** The
  installer imported the self-signed `pyre-codesign` key with `-A`, so
  any app could use it without asking; since 3.0 the state key's
  keychain item trusts plyd as signed by that identity, so any app could
  have signed its own "plyd" and read the state key. New identities are
  imported for `/usr/bin/codesign` alone. An existing identity is left
  as it is: narrow its private key's access in Keychain Access (the key
  under `pyre-codesign`, Access Control, remove "Allow all applications"
  and keep only codesign).

## [3.0.0] — 2026-11-05

The session state is encrypted, and the change is one way: 2.x can't
read `state.db`, and has no `ply store import` to bring an export back.

### Security

- **The session state is encrypted.** `~/.ply/state.redb` held every
  pane's screen and scrollback, which is terminal output and can hold
  any secret a program printed, as a plaintext file. It is now
  `state.db`, an SQLCipher 4 database whose 32-byte key is a generic
  password in the login keychain (`dev.dhishumb.ply`), made and read
  only by plyd; on Linux, the Secret Service or a 0600 key file. The
  first start of this version migrates `state.redb`, checks the copy
  (integrity, row counts, and a fresh open with the key read back from
  the keychain) and only then deletes it; old checkpoints are converted
  too. plyd never waits on the keychain: if the key can't be read
  without asking, it runs with persistence off and `ply ls` says
  `state: locked (run: ply store unlock)`. It never falls back to
  plaintext and never makes a new key over a state it can't open.
- **AI context files are kept an hour.** `~/.ply/run/ctx-<pane>.txt`
  and the AI's diff files are deleted once they're an hour old, as well
  as on a cold daemon start.
- **Secrets on screen no longer go to a remote AI provider.** The AI
  sidecar sends the origin pane's last 40 lines with every question,
  so an `env`, a `cat .env` or a curl with an `Authorization` header
  still on screen went to Anthropic, OpenAI or Copilot along with an
  unrelated question. For any provider not on localhost, the context,
  the question and the earlier turns now pass through a redactor first:
  AWS key ids, private key blocks, `Authorization` and `Bearer` values,
  GitHub, Slack, OpenAI and Anthropic tokens, JWTs, and the values of
  `TOKEN=` / `password:` style assignments become `[redacted]`, and a
  dim `[N secrets redacted before sending to …]` line says so. Ollama on
  localhost sees the text as before, and the local history keeps what
  you typed. The rules leave ordinary code and command output alone, so
  a secret in no known shape still goes out.
- **A pane asks before it reads your clipboard.** Any program in a
  pane, or the remote host behind an ssh, could read the whole
  clipboard with an OSC 52 query, silently, because answering was on by
  default for neovim's paste over ssh. `[clipboard] osc52_read` now
  defaults to `"ask"`: the first query in a session holds the reply and
  puts a y / n question on the window naming the pane, its program and
  title. `y` answers it and every later one in that session; `n` or Esc
  answers each with an empty clipboard, so the asker never hangs. Only
  a deliberate `y` counts (not Enter, not one typed as the question
  appeared), since it opens while you may be typing. `"allow"` and
  `"deny"` are the old behaviours, and the old `true` / `false` still
  parse as them.

- **A pane's answers to its own queries go to that pane only.** The
  replies ply types back for DA, DSR, colour and OSC 52 clipboard
  queries went through plain input, which a tab with synchronized input
  copies into every pane, so one pane's clipboard answer was typed into
  the others too, ssh sessions included. They now go to the pane that
  asked.

### Added

- **`ply store`**: `status [--json]`, `unlock` (let macOS ask for the
  key), `export <file>` and `import <file> [--replace]` (the state under
  a passphrase of 12 characters or more, for moving to a new Mac),
  `recover` (open it with an age recovery key) and `seal`. With an age
  recipient in `~/.config/dhishumb/recovery.pub` or
  `DHISHUMB_RECOVERY_PUB`, plyd keeps the key sealed to it as
  `db-key.age`. Secrets are read from the terminal with echo off or one
  line of stdin, never argv or the environment.

### Changed

- **`ply checkpoint` asks the daemon for its copy of the state**, which
  is consistent while it runs, instead of reading the file twice and
  hoping. `ply restore` clears a stale `-wal` beside the restored file.

## [2.9.0] — 2026-11-05

### Security

- **Dependencies have no known vulnerability.** `cargo audit` found 10
  in the AI sidecar's TLS stack (quinn-proto, rustls, rustls-webpki,
  webpki-roots) and unsound or yanked warnings for tokio and
  clipboard-win; `cargo update` clears all of them, and postcard no
  longer pulls the unmaintained atomic-polyfill. `scripts/audit.sh`
  (`cargo audit --deny warnings`) is now a release gate. The warnings
  left, all in the GPU text stack, are listed with reasons in
  `.cargo/audit.toml` and `docs/security.md`.
- **Ply's files are owner-only.** `~/.ply` and everything in it were
  created 0755 / 0644, so any user on the Mac could read `state.redb`,
  which holds every pane's scrollback, the checkpoints copying it, the AI
  history and the config backups. New files are 0600 in 0700
  directories, and `ply` and `plyd` tighten what is already there on
  every start, without following symlinks. Shells keep your own umask.
- **The AI sidecar's hand-off files no longer pile up.** Each pane shown
  to the AI left `~/.ply/run/ctx-<pane>.txt`, its last 40 lines, and
  every proposed diff left a patch, forever. A cold daemon start now
  removes them; a hot-swap keeps them for the panes it adopts.

### Added

- **`docs/security.md`**: what ply stores, who can read it, and a table
  of every way data leaves it: the environment shells get, AI providers
  and what each is sent, clipboard and OSC 52, URLs, spawned processes.

## [2.8.0] — 2026-11-05

### Added

- **`ply daemon stop [--force]`.** The only way to stop a plyd was to
  signal its pid, so a launcher's test suite that started scratch
  daemons under a temp `HOME` couldn't end them, and they piled up
  (and every one of them made the installer skip its hot-swap). The
  command stops the daemon on the current environment's socket the way
  SIGTERM does, saving every session first, and refuses while any
  session has running panes unless `--force`.
- **`ply close-pane <id> --session S --title T`.** Pane ids start over
  when the daemon does, so an id read from `ply ls --json` before a
  restart could close an unrelated pane. With either flag the close is
  refused, and nothing signalled, unless the pane is in that session or
  carries that `ply run --title` label.

### Fixed

- **`ply ls --json` is only JSON.** When `ply ls` had to start the
  daemon, its "spawning daemon" log line went to stdout ahead of the
  output. Logs now go to stderr, as `ply -f`'s help always said.
- **`ply ls` says what `*` means.** It marked every session running in
  the daemon, which read as "a window is open on it". `*` still means
  running; a session with a window open now also shows `(1 window)`.

## [2.7.0] — 2026-11-05

### Added

- **`ply run`, `ply ls --json` and `ply close-pane`, for launchers.** A
  script could only `ply send` keystrokes into a session's focused pane,
  which may be busy in an editor or an agent. `ply run <session> -- <cmd>`
  starts the command in a new tab (or `--split right|down`) in `--cwd`,
  labels it `--title`, focuses it in every window on that session and
  brings them forward, or opens one if none is; `--new` creates the
  session first, `--keep` holds the pane open after the command exits.
  `ply ls --json` reports every session's tabs and panes with each pane's
  cwd, foreground process, title and whether it is an idle shell, so a
  launcher can offer the session already sitting in a project.
  `ply close-pane <id>` closes one.

### Changed

- **Closing a pane gives its program 5 s to tidy up.** ⌘w, closing a
  tab and `ply close-pane` sent SIGHUP and then SIGKILL 200 ms later, too
  soon for a program that restores state on hangup (Issei puts the
  user's `.env` back). The foreground job now gets SIGHUP too, and
  SIGKILL waits 5 s.

### Fixed

- **The session picker finds a pane by its title.** The daemon reported
  every pane's title as empty, so the picker's search, which 2.6.0 said
  matched what a pane is running, only matched names. Titles now come
  from the daemon's own view of each pane.

## [2.6.0] — 2026-11-05

### Changed

- **The session picker searches every tab and pane.** Typing only
  filtered the session names, because a session's tabs and panes were
  rows only after you expanded it with Tab, so getting to a pane in
  another session took a scroll, a Tab and another scroll. A query now
  matches every session, tab and pane by session, tab and pane name and
  by what the pane is running, and shows each hit under its session and
  tab with the best one highlighted. Enter goes there. `*` works as a
  wildcard; the match is fuzzy anyway. With nothing typed it is the
  same collapsible tree as before.

### Fixed

- **A pane comes back whole after the screen locks.** While a display
  goes away, macOS can report the window as a sliver a few pixels wide
  rather than zero, and only zero was being ignored. The shells were
  resized to a column or two, the scrollback reflowed into dozens of
  rows per line, the history cap evicted most of it, and when the real
  size returned there was too little left to fill the screen: old
  output on the top half, blank below, new output landing in the
  middle. A window too small to hold a 20×4 grid is now treated like a
  zero-sized one, and the shells keep the last real size.
- **A running command's output re-wraps on every resize, not just the
  first.** With shell integration on, a resize leaves the prompt and
  command line to the shell and re-wraps the output after them, but the
  reflow dropped the mark where that output starts. The next resize
  took the whole command, output included, for the shell's rows and
  copied them as they were. So a long-running program that was
  narrowed and widened again (a screen lock that shrinks the window,
  then gives it back) kept its old output wrapped at half the width,
  with new output at full width below it. The output mark now survives
  the reflow.

## [2.5.1] — 2026-10-23

### Fixed

- **Italic text stays in the configured font.** A family with no italic
  face (FiraCode Nerd Font Mono, Monaco) matched nothing when a row
  asked for `Style::Italic`, and cosmic-text shaped the run in whatever
  proportional system font claimed the glyphs: Copilot's "thinking"
  status and kludge's search prompt came out in a sans, misaligned from
  the rest of the row. The renderer now checks the family once per font
  change and shapes italic cells with its italic face, its oblique face,
  or, when it has neither, its upright face.

## [2.5.0] — 2026-10-22

### Changed

- **A new pane joins the stack.** With dwm tiling on by default, every
  split took the master spot and pushed the pane being worked in down
  into the stack, so the cursor was never where the big pane was.
  `new_pane` now defaults to `"stack"`: the new pane goes to the bottom
  of the stack and the master stays put. `[layout] new_pane = "master"`
  brings dwm's attach-at-master back.

### Fixed

- **Leaked test daemons no longer block the hot-swap.** The installer
  hot-swaps the running daemon only when it is the one plyd on the
  machine, and it counted every process named plyd, including
  `target/debug/plyd` left behind by an integration test whose
  assertion failed before it killed its daemon. With seven of those
  around, three installs in a row marked the real daemon stale and
  left the window on the old build, until a newer `ply ls` tripped the
  daemon's own upgrade and stranded that window. Only daemons running
  the installed binary count now.
- **The font picker only offers fonts that can draw text.** macOS ships
  `GB18030 Bitmap`, monospaced and upright but with no outlines, and
  the picker listed it after Courier New; stepping onto it previewed a
  window of unreadable blocks. The picker and `font <name>` now require
  an outline for `M`, which also drops icon fonts, and `font <name>`
  for a family that is not installed says so instead of handing the
  window to the fallback.

## [2.4.0] — 2026-10-21

### Changed

- **dwm tiling is the default.** A tab now starts in master tiling, so
  the first `⌘d` gives a master and a stack without `layout master`
  first; the chord (`⌘p t`) turns it off and on per tab as before, and
  any one-shot `layout …` still turns it off. `[layout] tiling =
  "manual"` in config.toml brings back free splitting for new tabs.
  `[layout] masters` now also sets the count a new tab starts with.
- **Existing tabs convert once on upgrade.** When the daemon comes up
  on this build — hot-swap or restart — every tab a pre-2.4.0 daemon
  left in free tiling comes back in master shape, in its pane order,
  with `[layout] masters` master panes. Layouts now carry the protocol
  that wrote them, so a tab you turn the tiling off in under this build
  stays off across later restarts: the stamp is what tells "never had
  the choice" from "chose". Protocol 16.

## [2.3.0] — 2026-10-19

### Added

- **More than one master pane (dwm's nmaster).** The master column held
  exactly one pane; two editors side by side over a stack of shells
  meant leaving the mode. `masters +` / `masters -` (`⌘p =` / `⌘p -`)
  grow and shrink the master column of the tab one pane at a time,
  never below one: the first *n* panes of the order share the left
  column, the rest the stack, and with no more panes than masters the
  column is the whole tab, as in dwm. The order is untouched, so a
  pane promoted is still the first master and zoom from the first
  master still hands over to the next. The chip reads `MASTER×2`. The
  count is saved per tab and survives a restart. Protocol 15; layouts
  saved by 2.2.0 load with one master.
- **`[layout]` in config.toml.** `new_pane = "stack"` sends a new pane
  (a split, an embedded float, a pane moved in) to the bottom of the
  stack instead of the master spot — dwm's attachbottom patch, for
  keeping the master where it is. `masters = 2` is the count a tab
  starts with when `layout master` turns the tiling on. Both are read
  by the daemon per operation, so an edit applies to the next pane.

## [2.2.0] — 2026-10-19

### Added

- **dwm tiling per tab.** The layout presets were one-shot: `layout
  main-vertical` arranged what was there, and the next split went
  wherever you split, so a tab drifted out of shape within minutes.
  `layout master` (`⌘p t`) is sticky, the way dwm tiles a workspace:
  one master pane on the left, every other pane stacked in a column on
  the right, re-tiled after every change. A new pane — a split, an
  embedded float, a pane moved in from another tab — becomes the
  master and the old master heads the stack; closing a pane closes the
  gap, and closing the master hands the spot to the first of the
  stack. `promote` (`⌘⏎`, `⌘p p`) is dwm's zoom: the focused pane moves
  to master, and from the master itself the next pane takes over;
  outside the mode it swaps the pane with the first in the tree. `⌘←`
  `⌘→` set the master's share and it is kept across re-tiles, as is a
  resized stack. `⌘p w` reorders, `float` takes a pane out of the
  tiling and `embed` brings it back as master; stacked panes move as
  one unit. A MASTER chip shows in the title strip, the flag is saved
  per tab and survives a daemon restart, and any one-shot `layout …`
  turns it off. Protocol 14; layouts saved by older daemons load as
  before with the flag off.

## [2.1.0] — 2026-10-17

### Added

- **The popular themes are built in.** `[theme] preset` and the `themes`
  picker only knew ply's three presets unless Ghostty was installed to
  borrow themes from, so a fresh machine had no Tokyo Night. Twenty-two
  themes now ship inside the binary (the Ghostty copies of the
  iTerm2-Color-Schemes files): Tokyo Night with its Storm, Moon and Day
  variants, Catppuccin Mocha and Latte, Gruvbox Dark and Light, Nord,
  Monokai Pro and Classic, Solarized Dark and Light, Rose Pine, Kanagawa
  Wave, Everforest Dark, GitHub Dark and Light, Ayu Mirage, Night Owl,
  Snazzy and Material Ocean. Names match loosely (`tokyo-night`,
  `TokyoNight`, `Tokyo Night`) and a family word (`monokai`,
  `catppuccin`) means its headline variant. The picker lists the
  built-ins first, in that order, then what is on disk.
- **Your own themes in `~/.ply/themes/`.** Any Ghostty-format colour
  file dropped there is a theme named after the file, listed in the
  picker and accepted by `preset`; one spelled like a built-in replaces
  it. No rebuild, no Ghostty.
- **A font picker.** `fonts` in the palette lists every installed
  monospace face and draws the whole window in each one as you move
  through the list, the way `themes` does; it opens on the face in use.
  `font <family>` switches by name. `font size 15` (or `13.5`) sets the
  size; `⌘=` / `⌘-` zoom a point at a time and `⌘0` goes back, for this
  run only (`font bigger`, `font smaller`, `font reset` in the palette).
  A zoom survives a config reload.
- **A Ghostty-style title bar.** With decorations on, the macOS title
  bar sat above the window as a translucent band with blurred traffic
  lights and a blurred "ply" in it: on a transparent window the system
  bar is glass over the wallpaper. Now the lights float in plyterm's own
  tab strip, over the terminal's colours, with no title text; the strip
  takes the bar's height and its chips start right of the lights.
  `[window] titlebar = "native"` keeps the plain system bar. Clicking
  the strip anywhere but a chip drags the window, borderless or not.

### Fixed

- **A half-installed font no longer blanks every pane.** Picking
  `MesloLGS NF` on a machine that had only its Italic file left made
  the window draw colours and no text at all. cosmic-text matches a
  family's faces by exact style, so with no upright face the rows shaped
  in the system sans; every cell misfit its column, and the glyphs
  scaled to fit grew an ascent taller than the row, which cosmic-text
  took as a line below the buffer and dropped. A family without an
  upright face now falls back to the platform monospace with a warning
  in the log, the `fonts` picker leaves such families out, and a row's
  shaped text is never culled by its height again.
- **Pickers and the help open from the palette.** `themes`, `files`,
  `sessions`, `help` and `mode <name>` typed in the `⌘:` palette did
  nothing: the action opened the overlay and the palette, closing after
  a successful command, put the mode back to the terminal on the spot.
  The chords (`⌘g t`, `⌘e`, `⌘?`) never went through that path, which is
  why nobody missed it. The palette now leaves whatever the command
  opened on screen.

### Changed

- **Picking a theme or font sticks.** Enter in the `themes` picker used
  to keep the theme for the run and leave a hint to edit the config by
  hand. Enter in either picker, `theme <name>`, `font <name>` and `font
  size <n>` now write the choice to `~/.ply/config.toml` (the one key;
  comments and everything else stay as written) and say so on the title
  strip. Esc still reverts.
- **`[font] size` alone keeps rows in proportion.** `size = 16` without
  a `line_height` kept the 18 px rows of the 14 pt default, clipping
  tall glyphs. The line height now follows the size (14 → 18, 16 → 20.5)
  unless the file sets one; saving a size scales a hand-set line height
  by the same ratio.

## [2.0.1] — 2026-10-09

### Fixed

- **The rename cursor sits where you are typing.** In the sessions
  picker and the tab/pane editor the cursor bar was drawn one letter
  short: on `Signals` it sat on the final `s`, so the name looked
  stuck with one character that Backspace would not take. The field
  was fine; the bar was placed by counting cells, and the `→` in the
  prompt is a cell and a half wide in Iosevka, pushing the whole name
  half a cell right of the bar. The bar is now placed from the shaped
  glyphs, so it lands after the last letter in any font. The command
  palette's bar is placed the same way.
- **The rename editors take arrow keys.** Renaming a session, tab or
  pane, and typing in any picker, only ever edited at the end of the
  line: to fix one letter in the middle you deleted back to it and
  retyped the rest. ←/→ now move a character, ⌥←/⌥→ a word, ⌘←/⌘→ and
  Home/End go to the ends, forward Delete removes the character after
  the cursor and ⌥⌫ the word before it. A letter typed with ⌘ or Ctrl
  held is a chord and no longer also lands in the text.
- **The installer sees the daemon from a shell inside plyterm.** macOS
  `pgrep` leaves out the caller's own ancestors, and a shell in a
  plyterm pane has plyd above it. Run from there, the installer found
  no daemon, skipped the in-place switch and reported the daemon as
  unchanged, while the daemon swapped itself on the new window's
  handshake. Run from another terminal it behaved. It now asks pgrep
  for ancestors too, so the switch is done and reported by the
  installer wherever it runs.

## [2.0.0] — 2026-10-07

### Added

- **Upgrading the daemon no longer ends a shell.** plyd owns every PTY,
  so until now the only way onto new daemon code was to stop it, and
  every shell went with it — the installer held back and left you to
  pick the moment with `restart now`. The daemon now replaces its own
  code in place: it checks the new `plyd` (`--version`), saves every
  session, writes each pane's screen to a handoff file and execs the
  new binary over itself, carrying the PTYs and the listening socket
  across. Same pid, so every shell, editor and build in a pane keeps
  running, with its scrollback; the window loses the connection for a
  moment and reattaches to the same panes. The installer does this on
  its own when it installs a changed daemon (SIGUSR1), `upgrade` in the
  palette does it by hand ("already current" if nothing new is
  installed), and a new window meeting an older daemon triggers it
  instead of restarting the daemon. If anything fails before the exec,
  it is undone and the old daemon keeps serving. The first install of
  this release is the last one that has to restart the daemon the old
  way: the daemon running now predates the feature. Protocol 13.

### Changed

- **Installing no longer ends every shell.** `install.sh` SIGTERMed
  the window and then the daemon on every run, and the daemon owns
  every PTY: each install, even one that only touched the GUI, killed
  every shell, including the one the installer was running in. It now
  compares each fresh build with the one it installed last time (by
  hash of the unsigned build, since the installed copies are
  re-signed). If the daemon is unchanged, only the window is relaunched
  and every shell keeps running. If the daemon changed, nothing is
  restarted — a new window meeting the old daemon could replace it on
  the spot — and the installer says so. The moment is yours: type
  `restart now` in the palette (`⌘;`) to quit the window, restart the
  daemon and open plyterm again, with sessions, tabs, layout and
  scrollback restored. `restart` alone only explains what that does.
  `PLY_NO_RELAUNCH=1` still leaves a running plyterm alone.

### Fixed

- **A coding agent no longer comes back from a locked screen as a
  heap of stale frames.** The GUI draws from its own copy of each
  pane's terminal, fed by the daemon's output stream. Two things could
  put that copy a step out of line with the daemon's: output that
  arrived while a resize was in flight was wrapped at the old width on
  one side and the new on the other, and a client that fell behind the
  stream (a long lock, a busy spinner) was sent a clean re-render and
  then the queued output the re-render already included, so it landed
  twice. Claude Code and Copilot repaint only the lines they believe
  changed, so once the copy drifted it never healed — quitting the
  agent was the only way out. The daemon now publishes each chunk and
  each resize from inside the same critical section that applied it,
  stamps every event with a per-pane sequence, and a re-render tells
  the client which sequence it reflects so the stale tail is dropped.
  Every re-render is also preceded by the pane's size, so a hidden
  tab's split pane is no longer rebuilt at the window's width. A
  zero-sized window (a display going away on lock) no longer rounds to
  a 1×1 PTY. Protocol 12; the daemon restarts on first launch.
- **A renamed tab shows its name, not `2:name`.** The tab bar kept the
  index in front of the name you gave it, and nothing you typed could
  remove it. Unnamed tabs still read `Tab 2`; a named one reads as the
  name alone. The sessions picker keeps `Tab 2: name`, since there
  the number is what `⌘g 2` jumps to.
- **Renaming a tab keeps the name you typed.** `⌘t r` dropped you
  into the command palette with `rename tab ` already typed, and the
  palette lowercased the whole line and split it on spaces and
  hyphens before reading the name: `Build` became `build`, and
  `My-Work` or `build logs` were rejected as unknown commands.
  Backspace ate the command, and the current name was nowhere to be
  seen. `⌘t r` now opens the same inline editor `⌘r` gives a pane,
  seeded with the tab's name (empty for an unnamed `Tab N`), and Enter
  on an empty name says so instead of closing. The palette still
  matches commands loosely, but `rename tab`, `rename`/`rename
  session`, `new`/`new session` and `theme` now take their name
  exactly as typed — case, hyphens and spaces — so `theme one-dark`
  and `theme Catppuccin Mocha` resolve too.

### Known limitations

- The first install of 2.0.0 onto a running 1.x daemon still restarts
  that daemon once — it predates the swap and has no code to hot-swap
  with. The installer says so instead of claiming a swap it can't do.
- Hot-swap is verified on macOS only.
- A window still attached two swaps back, that never reconnected in
  between, is stepped aside for rather than adopted — the handoff
  manifest it would need is already gone.

## [1.5.1] — 2026-09-27

### Fixed

- **Borders no longer break on rows with symbols the font lacks.** A
  row is shaped as one run of text, so every glyph sits where the
  advances before it put it. A character drawn from a fallback font
  (`⎇` from the system font, a Nerd Font icon, a CJK or emoji glyph)
  is rarely exactly one cell wide, and everything after it on the row
  slid sideways while the backgrounds and the cursor stayed on the
  grid — a lazygit or kludge frame came apart at the first `⎇`, and
  kept drifting for every such glyph after it. Each shaped row is now
  measured against the grid, and a cell whose glyph misses its width
  by more than half a pixel is reshaped at the font size that makes it
  fit, so the rest of the row lands back on its cells. Rows where
  every glyph already fits, which is nearly all of them, take no
  second pass. `PLY_GLYPH_SNAP=off` turns it off for comparison.

## [1.5.0] — 2026-09-22

### Changed

- **The which-key sheet replaces the hint bar.** The bottom strip cost
  a terminal row all day, reflowed every shell when toggled, and in
  normal mode tried to fit thirty chords on one line and clipped most
  of them — the one place nobody needed a list. Now the keys appear
  the way doom-emacs shows them: pause after a group chord (`⌘p`) and
  a sheet lays over the bottom of the grid with that level's letters
  in alphabetical columns, prefixes spelled `+resize`; hold ⌘ by
  itself and the same sheet lists the direct chords with the groups
  marked `+panes`. Each key walks a level deeper (`⌘p` then `r` shows
  the resize keys) and the sheet closes the moment the chord completes
  or `Esc` backs out. A chord typed at speed never sees it, because the
  clock restarts on every key; `which_key_delay_ms` under `[keys]` sets
  the pause (300, or 0 for at once). Copy, search and confirm show
  their keys the same way, with the search query or the warning on the
  sheet's title row. Nothing is reserved: the PTY never resizes because
  ⌘ paused, and pane text is clipped out from under the sheet. `⌘.`
  (`keys` in the palette, `hints` still accepted) opens the sheet for
  the current level and holds it until `Esc`. `⌘?` fuzzy help is
  unchanged. A daemon refusal, which used to show on the bar, now shows
  on the title strip for six seconds.

### Fixed

- **The window no longer holds gigabytes of fonts it never uses.** The
  text shaper keeps one font system per core so rows reshape in
  parallel, and each one fully loaded every monospaced face on the
  machine the moment it was built — for the fallback path of a
  `family`-less config, which a named family never takes. With a big
  collection installed (Iosevka ships 162 faces a file) that was 2.4 GB
  allocated at startup and never touched again; Activity Monitor showed
  it as a slow climb as macOS compressed it. Every font system is now
  cloned from one scan, and with a named `family` none of them loads
  faces up front: the four the grid draws with are warmed on each core
  instead, and fallback still picks the same font for every glyph. The
  window drops to about 100 MB and opens in half the time (1.2 s → 0.5 s
  to the first frame here); shaping speed is unchanged.

## [1.4.1] — 2026-09-17

### Changed

- **`install.sh` relaunches a running plyterm.** An upgrade used to
  install the binaries and leave the old client and daemon running the
  old code, so you quit and relaunched by hand — and a `ply` typed
  before you did met the old daemon, which exits on the version mismatch
  and takes every shell with it at a moment nobody chose. The installer
  now says so and does it: SIGTERM the client, then the daemon (its
  clean-shutdown save keeps layout and scrollback), then `open` the app
  from a helper that outlives the shell the script ran in — because
  that shell is usually a plyterm pane. `PLY_NO_RELAUNCH=1` opts out.
- **`install.sh` warns when another `ply` shadows the one it installed.**
  Being on `PATH` was checked; being *first* on it was not, so an older
  copy in a previous prefix or a tarball directory kept winning every
  `ply` command — and an old enough one treats an unknown argument as a
  session name and opens a window. The installer now names both paths.

## [1.4.0] — 2026-09-16

### Changed

- **Keymap: the ⌘ chord you already press is the prefix, and `⌘;` is
  gone.** Nothing is longer than two keys. `⌘p` panes, `⌘t` tabs, `⌘s`
  sessions, `⌘g` go/find — press one, then a single letter (`⌘p s`
  split down, `⌘p m` move pane to…, `⌘t n` new tab, `⌘g [` copy mode,
  `⌘g /` search). The old shape was a separate leader key *then* a
  letter, which is three presses for everything that isn't a fast path
  and puts `;` under the little finger before you have even started.
  The things you do every minute stay one chord: `⌘d` `⌘w` `⌘z` `⌘n`,
  `⌘hjkl`, `⌘`+arrows, `⌘[` `⌘]` `⌘1-9`, `⌘o` `⌘e` `⌘f` `⌘i`. The
  palette moves to `⌘:` (bound as `⌘;` too — with ⌘ held, macOS reports
  the unshifted key) and maximise to `⌘u`; `⌘p` and `⌘t` are groups
  now rather than "new pane" / "new tab", which are `⌘p n` and `⌘t n`.
  The hint bar lists a group's letters while it waits, so the map is
  discoverable rather than memorised. No code changed — modes were
  always an open, string-keyed set, so this is the preset TOML plus the
  help text.

### Added

- **Move a running pane to another tab — or another session — with
  `⌘; M`.** The sessions picker opens and asks where it should go;
  Enter on a session sends it to that session's active tab, Enter on a
  tab row sends it to exactly that tab, and you stay where you are. The
  process keeps running throughout: a pane's PTY lives in its session's
  pane map rather than in a window tree, so the move is bookkeeping
  plus pointing the pane's output at its new session's clients. The
  screen is re-rendered on arrival instead of sitting blank until the
  program next prints. A session that exists only on disk is brought up
  to receive the pane. Moving a single-window session's last pane is
  refused — it would leave a session with nothing in it — and so is
  moving the last tiled pane out of a tab that has floating panes, which
  would close the tab and kill them. A refusal shows in the hint bar.
  Protocol version 11 (`MovePaneTo`).

## [1.3.0] — 2026-09-15

### Fixed

- **The sessions picker showed no tabs for a session you weren't
  attached to.** `ListSessions` described the live sessions from memory
  and everything else as `pane_count: 0` with an empty window list, so
  every detached session read as `(0 panes)` with nothing under it —
  its tabs appeared only once you attached, which looks exactly like a
  session that lost them. A detached session now describes itself from
  its saved layout, which is the layout it will come back with. The
  pane ids in those rows are the saved ones and get remapped on attach,
  so the tab index is what actually moves you; focusing a stale id was
  already a no-op.
- **Zoom follows the focus.** A zoomed window renders exactly one
  pane, but `set_focus` never touched `zoomed` — so focusing a
  neighbour while zoomed left the old pane on screen and sent your
  keystrokes to one you couldn't see. Focus now drags the zoom with
  it, floats excepted (they're drawn over the zoom anyway), which is
  what makes cycling panes full-screen work at all.
- **Terminal text no longer draws over popup cards.** Every text area
  in a frame — terminal rows included — goes into one
  `text_renderer.render()` that runs after the quad pass, and the
  finder and help modals draw their scrim and card as quads, so the
  grid's glyphs painted straight over the card and tangled with the
  text on it. It read as washed-out modal text; no alpha value could
  have fixed it, because the interference was layering, not
  transparency. Pane rows, stack bars, images and the block cursor now
  sit out a frame that a full-screen modal owns. The card itself is
  opaque — the scrim still honours `bg_opacity`, so the desktop shows
  through around it — and dim text mixes 70% toward fg against the
  card's own ground instead of 50% against the window bg.
- **The rename prompt stopped printing the name twice.** The prefix
  spelled out the old name and the input was *also* seeded with it, so
  renaming read `rename work → work`. On a tab row it was worse: the
  prefix ran through `tab_display_name`, so the picker's `Tab 2: `
  decoration leaked into the prompt as `rename Tab 2: foo → foo`. The
  prefix now names the kind being renamed — `rename session → `,
  `rename tab → `, `rename pane → ` — and the editable name stays in
  the input where it can be edited. The hint line under it said "the
  highlighted session's name" for tabs and panes too; it names the
  right thing now.
- **`⌘b` reclaims the title-bar space.** Toggling decorations left the
  window frame exactly where it was, so dropping the title bar opened
  a strip of dead space at the top of the screen instead of the grid
  growing into it. The zoom is re-applied across the toggle, reading
  `is_maximized()` first — because once the title bar is gone macOS
  stops reporting the frame as zoomed.
- **Resizing a split no longer leaves prompt fragments behind.** The
  reflow now passes the shell's own rows (its current prompt and
  command line, delimited by the OSC 133 marks) through unchanged —
  clipped when narrowing, never re-wrapped — so zsh's post-SIGWINCH
  repaint (cursor-up its own line count, clear) lands on the right
  rows. A two-line prompt with a right-aligned clock used to gain a
  row on every narrowing, leaving purple `~` blocks strewn around the
  pane. Prompt marks now survive a resize instead of being dropped.

### Added

- **Scrollback survives a daemon restart.** Restoring a session put the
  panes back in the right places and then started every one of them at a
  bare prompt: the layout was on disk, what you had been reading was not.
  plyd now dumps each pane's screen and history alongside the layout, and
  paints it back before the replacement shell writes a byte, so a restart
  (or a crash) comes back to the output you were looking at. The shells
  themselves are still new — plyd owns the PTYs, so nothing that was
  running can outlive it — and panes still respawn in their saved cwd.
  Saved every 30s and on clean shutdown, gated on the panes' `Term`
  revisions so an idle session writes nothing; `PLY_REPLAY_FLUSH_SECS`
  tunes the interval. 1000 rows per pane, and a pane whose dump is
  outsized is trimmed hard rather than allowed to bloat the state file.
- **`⌘n` creates a session from the sessions picker.** Creating one
  only worked through the "no matches — Enter creates with this name"
  fallback, so as soon as what you typed was a prefix of an existing
  session the picker attached to that one and there was no way to make
  the new one at all. `⌘n` (or `Ctrl-n`) now creates outright: named
  from whatever is typed, or the first unused `session-N` when the box
  is empty. Footer and help updated to say so.
- **`ply checkpoint [--stop] [name]`**, `ply checkpoints`, `ply restore
  <name>`: copy state + config under `~/.ply/checkpoints/<name>/` with
  a README of the sessions and how to resume, for the moment before a
  reboot or OS upgrade. Without `--stop` the daemon keeps running and
  `state.redb` is copied via two identical reads; with it plyd is
  stopped first (every shell ends) for a guaranteed-consistent copy.
- **plyd saves every session on SIGTERM / SIGINT** before exiting, so
  a shutdown, `pkill plyd`, or `ply checkpoint --stop` never loses the
  last few seconds of layout changes (the periodic flush is 5s).

### Changed

- **Persisted scrollback is a re-render, not a recording.** What goes to
  disk is the primary screen and its history — never the alt screen,
  mouse tracking, bracketed paste, application cursor keys or the charset.
  The program that set those is gone by definition, and the fresh shell
  taking its place has no way to turn them back off.
- **`⌘z` zooms, `⌘n` focuses the next pane** (`⌘;` Tab for the
  leader), so `⌘z` then `⌘n` walks a tab's panes one full-screen at a
  time. `FocusNext` already existed as a palette action with no key on
  it.
- **The title strip drops the "pane 1 of 2" counter.** The focused
  pane is already the one wearing the active border, so a count of
  where it sits in the layout told you nothing you couldn't see. The
  strip shows just the pane's label, and `PaneRender::index` goes with
  it — nothing else read it.
- `⌘⇧p` splits down (beside `⌘p` new pane); leader `s` still works.
- **Resize is finer and consistent.** Each `⌘`-arrow press moves the
  divider 2% of the parent split (was 5%), and it always moves in the
  direction pressed — previously `⌘←` moved the divider right when the
  focused pane was on the right of it.

- **Daily chords on ⌘ + arrows.** `⌘p` new pane, `⌘←↑↓→` resize,
  `⌘⇧←↑↓→` move focus (`⌘hjkl` still works); the file picker moves to
  `⌘e`; prompt jumps are leader `<` / `>`. After a day of real use the
  leader-only resize and focus were too slow for the things you do
  every minute.
- **`ply` from a shell returns immediately.** A GUI launch typed at a
  prompt re-launches through `/Applications/Plyterm.app` when it's
  installed (proper Dock icon, no process pinned to the shell), else
  spawns itself detached. `ply -f` keeps the old attached behaviour
  for logs.

- **Keymap: leader instead of ⌘⇧.** The default preset keeps the
  unshifted ⌘ fast paths (`⌘d` `⌘w` `⌘hjkl` `⌘p` `⌘f` `⌘o` `⌘i` `⌘r`
  …) and adds a tmux-style leader: `⌘;` then one key (`s` split down,
  `x` close, `z` zoom, `r` / `m` sticky resize / move, `t` `w` `n` `p`
  `1-9` `,` `b` `y` tabs, `o` `e` `g` finders, `/` search, `[` copy
  mode, `:` palette, `?` help, `a` `i` AI, `u` maximise, `!` wipe
  sessions). Every ⌘⇧ chord is gone; `⌘t` is now new tab (was a file
  picker alias), `⌘x` closes it, `⌘1`-`⌘9` jump to tabs, `⌘[` / `⌘]`
  cycle them. Alt
  is unused so AeroSpace-style window managers keep it. The chord that
  entered a mode now leaves it again.
- **Keymaps are TOML files.** The `ply` and `zellij` presets live in
  `crates/ply-config/keymaps/*.toml` (embedded in the binary). Drop
  your own in `~/.ply/keymaps/<name>.toml` and set `[keys] preset =
  "<name>"` (a user file with a built-in's name replaces it; a path
  works too). Files may `extends` another preset, set
  `ctrl_shift_alias` / `passthrough`, and bind `[modes."*"]` into every
  mode. `ply keymaps` lists presets, `ply keymap <name>` prints one.
- **Session picker** lists session → tabs → panes (Enter on a tab row
  switches to it; `⌘r` renames a tab of the attached session), uses
  the same border, input field, dim and accent colours as the help
  modal, and its footer says `⌘r` / `⌘⌫` instead of `⌘R` / `⌘Del`.
  Protocol version 10: `SessionInfo.windows` carries per-tab pane
  lists (older daemons still work; their panes show as one tab).
- **Help overlay** is a fixed-size bordered modal with a category
  sidebar and fzf-style fuzzy search (nucleo) across every binding and
  recipe; `↑↓` walk categories or hits, the selected hit expands to its
  full text. Recipes now cover tabs and the leader; the stale "plyterm
  doesn't have tabs" line is gone.

## [1.2.0] — 2026-09-13

### Changed

- **Renamed to plyterm.** The project, repo and app bundle are
  `plyterm`; the commands are `ply` (GUI + CLI), `plyd` (daemon) and
  `ply-ai` (sidecar); config and state live in `~/.ply/`; env vars
  are `PLY_*`; shells see `PLY=1`; the zsh hooks are `ply.zsh`. The
  first `ply` launch moves an existing `~/.pyre/` to `~/.ply/` and
  stops the old `pyred` (sessions return from disk with fresh shells,
  like any upgrade). `preset = "pyre"` in `[theme]` still works as an
  alias of `ply`. New icon: four tiled panes, one lit.

### Added

- Diff viewer: `diff [staged | <rev> | <a> <b> | <file.patch>]` opens a
  pane running `delta` (side by side when wide), `bat -l diff`, or
  `less`; copy-mode `d d` uses it too; `/diff` in the AI sidecar shows
  the last answer's diff (`SplitPaneIn`, protocol version 9).
- Stacked panes (zellij-style): `stack` / `unstack`, `new stacked
  pane`, `stack next` / `stack prev`; collapsed members show as
  clickable one-row title bars, up / down focus walks the stack, and
  stacks persist across restarts. zellij preset `Ctrl+p s` / `S`,
  `Alt+s`. Protocol version 8.
- `themes` in the palette: a theme picker listing the presets and
  every Ghostty theme, applied live to the window as you move through
  the list. Enter keeps it, Esc puts the previous theme back.

## [1.1.0] — 2026-09-12

The daily-driver release: everything in
[docs/plans/daily-driver.md](docs/plans/daily-driver.md) except
scrollback recall. Terminal correctness for nvim / emacs / lazygit,
snappiness work, zellij-parity multiplexing (tabs, zoom, sync,
floating panes, layout presets, prefix-mode keymaps, per-client
focus), shell integration, and the AI sidecar with terminal context.
Protocol version 7: the first launch restarts the daemon and restores
sessions from disk with clean prompts. Docs and installer refreshed
for the private-repo download flow (`gh release download`), the
zellij preset, and every feature above; the tarball now ships
`docs/USER_GUIDE.md`.

### Added

- tmux-style attach: the daemon keeps a terminal state machine per
  pane and sends a clean re-render on attach (and to resync a client
  that fell behind) instead of replaying raw output. A daemon
  restart gives a fresh shell in each pane's saved directory with
  no stale text.
- `[window] blur` — macOS background blur behind a translucent
  window, matching Ghostty's `background-blur`.
- Kitty keyboard protocol, level 1 (disambiguate escape codes):
  push / pop / set / query with one flag stack per screen. Esc and
  every Ctrl / Alt modified key become `CSI codepoint ; mods u` when
  an app opts in.
- Modifier parameters on arrows / Home / End / F-keys / tilde keys
  (`CSI 1 ; m A`), so Ctrl+Arrow word-jump, Shift+Arrow and
  Alt+Arrow reach the application. DECCKM `ESC O` forms honoured.
  Ctrl+Backspace, F13–F20.
- Mouse forwarding: press / release / drag / motion go to any app
  that asked for DEC 1000 / 1002 / 1003 (SGR or X10 encoding), with
  Shift as the "select anyway" override. Middle / right buttons too.
- DEC 1004 focus reporting (`CSI I` / `CSI O`) on window focus and
  when focus moves between panes.
- DEC 2026 synchronized output: a TUI's repaint is held until ESU
  and drawn in one frame. 1 s / 4 MiB safety release.
- DECRQM replies for every tracked DEC mode.
- Underline styles (double, curly, dotted, dashed) and colour
  (SGR 58 / 59); strikethrough and hidden are now drawn.
- `[shell] program` and `[shell] login` in `config.toml`. Login
  shell defaults on for macOS so `path_helper` runs.
- New panes open in the source pane's cwd; restored sessions respawn
  each shell in its saved cwd; fresh sessions start in `$HOME`.
- Release-version handshake: a daemon from another release replies
  `VersionMismatch`, persists and exits, and the client spawns the
  matching `plyd` next to its own binary. Upgrading no longer kills
  the window silently. Protocol version is now 2.
- `ply send [-n] <session> <text>` types into a session's focused pane
  without attaching (new `SendInputTo` message; protocol version 3).
- Snappiness: idle blink frames went from ~14 ms to ~0.4 ms (per-row
  revision cache, cursor drawn as an overlay above the text, hint bar
  reshaped only on change, blink timer gated on cursor style). Surface
  loss is recovered instead of wedging the window; window drags
  reconfigure once per frame. The daemon runs multi-threaded,
  coalesces PTY reads, and resyncs a lagging client from screen state.
  ⌘f ripgrep is debounced and cancelled when superseded; ⌘p reuses a
  walk from the last minute.
- Windows (tabs) inside a session, zellij/tmux style: new / close /
  next / prev / go-to-N / rename / move, zoom (one pane at full size),
  synchronized input across a window's panes, and break-pane (move a
  pane into its own tab). The tab bar shows the attached session's
  windows; the strip meta shows `ZOOM` / `SYNC`. Persisted across
  daemon restarts. Protocol version 4.
- Layout presets: `layout even-horizontal | even-vertical |
  main-vertical | main-horizontal | tiled | next` (zellij preset:
  `Ctrl+p Space` cycles). Protocol version 7.
- Themes: `theme <name>` and `[theme] preset` accept any Ghostty theme
  name (the 400+ in the Ghostty.app bundle and `~/.config/ghostty/themes`)
  or a path to a Ghostty-format theme file. Opacity stays yours.
- `[window] cols` / `rows` set the initial grid size.
- OSC 52 read side: clipboard queries are answered (neovim's OSC 52
  provider pastes over ssh this way); `[clipboard] osc52_read = false`
  answers with an empty clipboard instead.
- Floating panes: a per-window layer drawn above the tiles (float /
  embed / toggle / new / move / resize), persisted across restarts.
  Protocol version 6.
- File picker and ripgrep show a preview column: the first lines of the
  highlighted file, or the lines around the hit.
- Two windows on one session run at the smaller window's size and
  grow back when it detaches (tmux semantics); before, the last
  resize won and the other window was cut off.
- Each attached client keeps its own active window and focused pane,
  so two plyterm windows on one session can sit on different windows /
  panes. New attaches land on the session's last activity, which is
  also what gets persisted.
- `theme <name>` in the palette switches the colour preset live.
- Scrollback search (`⌘⇧f`, palette `search`, zellij scroll-mode `s`):
  incremental, case-insensitive, matches highlighted, Enter / ⇧Enter
  step older / newer.
- The `⌘?` help overlay now lists the live key bindings (preset +
  overrides, per key mode) ahead of the static recipes.
- Pane swap (`move pane <dir>`, zellij Ctrl+h move mode).
- `[font] ligatures`.
- AI sidecar: `kind = "aalpaca"` provider (auto-starts `aalpaca serve`,
  identity header, readable policy denials); terminal context (cwd,
  last command exit + output, screen) from the origin pane sent with
  every turn; `/ctx`, `/paste`, `/run`. The sidecar also knows plyterm
  itself: a current feature summary in the system prompt plus the
  live key bindings and palette command list written at launch
  (`PLY_AI_KEYMAP`, `/keys`), so "which key does X?" is answered
  from the user's actual keymap with any provider. Ollama requests
  use an 8k context.
- Shell integration for zsh via a ZDOTDIR shim (no dotfile edits):
  OSC 7 cwd and OSC 133 prompt marks. Jump to previous / next prompt
  (`⌘↑` / `⌘↓`), copy last command output, pickers open in the pane's
  directory, copy-mode command injection refuses to type into a pane
  that isn't at a prompt. `⌘`-click opens URLs, OSC 8 hyperlinks and
  `path:line` references.
- Reflow on resize: soft-wrapped rows are rejoined and re-wrapped at
  the new width, in the screen and the scrollback, so narrowing the
  window no longer truncates text and widening un-wraps it. Soft
  wraps survive an attach (the daemon's screen dump preserves them).
- Configurable keybindings: `[keys] preset = "plyterm" | "zellij"` plus
  per-chord overrides and zellij-style key modes (`[keys.modes.<name>]`).
  Every binding maps to a palette action, so the `⌘⇧p` palette now
  reaches everything (it covered 6 of 18 chords before).
- Config: `[font] family`, `[window] padding`, `[cursor] shape` /
  `blink`, `[scrollback] lines`, `[bell] visual` / `audible`.
- Daemon socket is owner-only (dir 0700, socket 0600) and connections
  from other uids are rejected.
- CI runs `cargo fmt --check` and `cargo clippy -D warnings`.

### Fixed

- `CSI > 1 u` (nvim / fish / helix startup) ran DECRC and jumped the
  cursor; `CSI > 4 ; 2 m` (modifyOtherKeys) was applied as SGR
  underline + faint.
- A wide character printed in the last column overwrote it instead
  of wrapping; U+FE0F emoji presentation stayed one cell wide; ZWJ
  emoji sequences split across cells.
- Reachable panic when a staged diff path contained a multi-byte
  character at the hint bar's truncation point.
- Bracketed paste strips an embedded end marker.
- `pane_exit` integration test was flaky under parallel load.
- Reattaching showed garbled "random" text: the replay ring was cut
  at an arbitrary byte and could start inside an escape sequence.
- Docs: probe script that nothing generates, `⌘⇧m` / `⌘t`,
  `[mouse]`, palette `rename` semantics, AI prompt's wipe chord.

## [1.0.0] — 2026-05-25

The daily-driver milestone. No functional changes from 0.1.4 — the
version bump marks plyterm as feature-complete for everyday use on
Apple Silicon macOS. Subsequent breaking changes will require a
major bump per [semver](https://semver.org/spec/v2.0.0.html).

What's considered stable as of 1.0:

- GPU-accelerated terminal emulator (vte-based parser, wgpu +
  glyphon renderer, sRGB-correct compositing, parallel reshape via
  rayon).
- tmux-style multiplexer with sessions, splits, named panes, vim-
  style copy mode, scrollback ring buffers that survive a daemon
  kill (priming via `\e[?1049l` + dim "[restored from previous
  session]" separator).
- Mouse: drag-select + copy-on-release, double/triple-click word
  and line, click-to-focus pane, drag pane dividers to resize.
  Configurable via `[mouse] enabled`.
- Live config hot-reload: theme / font / cursor / mouse /
  decorations all apply on save of `~/.ply/config.toml`.
- Session tab bar across the top strip; click-to-switch.
- AI sidecar (`ply-ai`) with Ollama (default, auto-detected
  models), Anthropic, OpenAI-compatible gateways, and GitHub
  Copilot providers, plus `[ai.profiles.<name>]` for home/work
  splits.
- Kitty graphics protocol — full pipeline: APC capture, chunked
  transmits, rayon decode, wgpu texture upload, draw quads with
  `c=`/`r=`/`z=`/`X=`/`Y=` honored, cell masking under images,
  `a=t`/`a=p`/`a=d`/`a=q` actions, 256 MiB byte-budget eviction.
- Code signing for TCC grant persistence: `install.sh`
  auto-generates a `ply-codesign` self-signed cert on first
  run and signs every binary + bundle thereafter, so macOS
  Documents/Downloads/Desktop access grants survive rebuilds.

Known limits in 1.0:

- macOS Apple Silicon only. Linux + x86_64 Mac builds work from
  source but daemon integration tests aren't shaken out there;
  release tarballs are aarch64-apple-darwin only.
- Not notarized (no Apple Developer ID). Other machines see a
  Gatekeeper warning on first launch of a downloaded tarball.
- Cold-launch session picker still blocked on the macOS winit
  visibility/maximize composite issue (see `project_backlog`);
  the in-session picker (`⌘ p t`) is the production path.

[1.0.0]: https://github.com/dhishumb/plyterm/releases/tag/v1.0.0

## [0.1.4] — 2026-05-24

Two macOS install-quality fixes that shipped tooling-only changes —
no new in-app features.

### Fixed

- **Shell inside plyterm was running under Rosetta 2 on Apple Silicon.**
  `/bin/zsh` and `/bin/bash` ship as universal binaries with `arm64e`
  + `x86_64` slices but no plain `arm64` slice. plyd is built as
  plain `arm64`, and `portable-pty` spawns through Rust's
  fork+exec path without calling `posix_spawnattr_setbinpref_np`.
  dyld then didn't fall through to `arm64e` and picked `x86_64`,
  leaving the shell translated. The visible symptom was `brew
  install <pkg>` refusing to run with "Cannot install under
  Rosetta 2 in ARM default prefix". Fix: wrap the spawn in
  `/usr/bin/arch -arm64` on macOS aarch64 builds so the loader
  is told an arm64-class child is wanted.

### Added

- **Auto-create the `ply-codesign` cert.** `install.sh` now
  generates a 2048-bit self-signed code-signing cert, imports it
  into the login keychain, and marks it as trusted on first run.
  The macOS TCC framework keys access grants to the cert's
  identity — without one, every rebuild changes the cdhash and
  re-prompts the user for Documents/Downloads/Desktop access.
  Cert generation uses `openssl req` + `openssl pkcs12` (a
  non-empty PKCS#12 password sidesteps macOS's
  "MAC verification failed" import bug; non-critical keyUsage
  sidesteps codesign's "Invalid Key Usage for policy" rejection).
  Set `PLY_SKIP_CODESIGN=1` to opt out.
- **`scripts/install.sh` and `scripts/macapp.sh` now sign**
  `~/.local/bin/{ply,plyd,ply-ai}` and `/Applications/Plyterm.app`
  with the `ply-codesign` identity (or whatever
  `PLY_CODESIGN_CERT` points at).
- **`docs/CODE_SIGNING.md`** — what TCC is, what the cert does,
  the env vars, and a Keychain Access fallback for users who'd
  rather create the cert by hand.

[0.1.4]: https://github.com/dhishumb/plyterm/releases/tag/v0.1.4

## [0.1.3] — 2026-05-24

General mouse support, live config reload, a session tab bar across
the top, and a sanity-net CI workflow. No breaking changes — every
new knob defaults to the v0.1.2 behavior.

### Added — mouse

- **Drag-select + copy-on-release.** Click and drag inside a pane to
  select text; on mouse-up the selection lands on the system clipboard
  (Ghostty/iTerm default). Cmd+V to paste, as before.
- **Double-click → word, triple-click → line.** Two clicks on the
  same cell within 400 ms expand to the surrounding non-whitespace
  run; three clicks expand to the full line.
- **Drag pane dividers to resize.** Drop the cursor on a split
  boundary and drag — plyterm walks the pane tree to find the right
  ancestor split and streams incremental `ResizeSplit` messages so
  the daemon reflows live.
- **`[mouse] enabled = true` config knob.** Single toggle (default
  on) that gates all of the above. Existing per-pane SGR mouse
  forwarding to TUI apps (vim/htop) is untouched — it's driven by
  the app's own DECSET requests and stays always-on.

### Added — config hot-reload

- `~/.ply/config.toml` is now file-watched
  (`notify-debouncer-mini`). Saving the file re-applies theme colors,
  font size + line height, cursor blink interval, mouse toggle, and
  window decorations live — no relaunch.
- `bg_opacity` crossing the 1.0 (transparent ↔ opaque) threshold
  still requires a restart (winit can't toggle that flag after
  window creation) and logs a warn so the user knows.

### Added — UI

- **Session tab bar.** The top strip now shows every session the
  daemon knows about as a horizontal tab; the attached one is
  filled with the orange ember accent. Click a tab to switch — uses
  the new mouse plumbing under the hood (`ClientMsg::Attach`).
- **One-line help footer.** The bottom hint bar is constrained to a
  single row at every window width — chips past the right edge get
  clipped instead of wrapping to a second line (the old 2-row layout
  looked odd at narrow widths).

### Added — CI

- `.github/workflows/ci.yml` runs `cargo check` + `cargo test`
  (workspace-wide, `--locked`, `--test-threads=1`) on every push to
  main and every PR. macos-14 (M1) runner, free on public repos.
  Release path stays "build locally → tag → upload" via
  `scripts/release.sh` — CI is purely a safety net.

### Fixed

- `crates/ply-daemon/tests/scrollback_persistence.rs` was last
  touched in v0.1.0 and still asserted the pre-v0.1.2 "scrollback
  is discarded on daemon restart" behavior, which contradicted the
  v0.1.2 changelog. Flipped to assert the actual restore behavior
  (renamed to `scrollback_restored_after_daemon_restart`).

### Internal

- `ply_mux::split_rect` is now `pub` so the divider hit-test in
  `ply-gui` can compute child rects without duplicating the
  layout math.

[0.1.3]: https://github.com/dhishumb/plyterm/releases/tag/v0.1.3

## [0.1.2] — 2026-05-23

Patch release: session scrollback now actually survives a daemon
restart, plus AI profiles + GitHub Copilot support so one config
can drive different environments (home → ollama, work → copilot,
etc.).

### Added — multiplexer

- **Scrollback restoration on daemon restart.** Previously the
  daemon's `recreate_from_saved` deliberately discarded saved replay
  buffers because they could overlay on top of a fresh shell. It now
  primes each new pane's replay from the saved bytes with a
  `\e[?1049l` prelude (so a daemon kill mid-nvim doesn't strand the
  user in a stale alt-screen) and a dim `[restored from previous
  session]` separator. Reopening plyterm brings back the previous
  output above the new prompt.

### Added — chords

- **`⌘⇧M`** toggles window maximize. `⌘M` is left alone for the
  macOS minimize-to-Dock global.

### Added — AI

- **Profiles** (`[ai.profiles.<name>]` + `default_profile` +
  `PLY_AI_PROFILE` env + `--profile <name>` flag). Resolution chain:
  `--provider` → active profile's `default` → `[ai].default` →
  first provider. Lets one config serve home / work / wherever
  without editing the providers themselves.
- **GitHub Copilot provider** (`kind = "copilot"`). Calls
  `gh auth token` once per session, exchanges via
  `/copilot_internal/v2/token`, caches the short-lived Copilot
  session token in-memory (refreshes 60 s before expiry), streams
  through `api.githubcopilot.com/chat/completions` with the
  required `Editor-Version` + `Copilot-Integration-Id` headers.
  Free Copilot models (`gpt-4o-mini`, `claude-3.5-sonnet`, etc.)
  work out of the box on any Copilot subscription.
- README + `docs/USER_GUIDE.md` cover the new config shape plus
  a generic `kind = "openai"` block for corporate gen-AI gateways.

### Fixed

- `scripts/macapp.sh` no longer fails inside a release tarball where
  `Cargo.toml` doesn't exist — falls back to parsing
  `ply --version` for the bundle version.

### Tests

- 4 new profile-resolution cases in `ply-ai`'s lib tests; all 7
  green.

[0.1.2]: https://github.com/dhishumb/plyterm/releases/tag/v0.1.2

## [0.1.1] — 2026-05-22

Patch release: app icon support in the OS chrome + an opt-out for the
`TERM_PROGRAM=ghostty` masquerade.

### Added

- **Window icon** baked into the GUI binary (`include_bytes!` of the
  256×256 PNG) so the macOS title-bar and Linux/Windows taskbars all
  show the plyterm flame.
- **macOS `.app` bundle support** — new `scripts/macapp.sh` builds
  `dist/Plyterm.app` (or `--install` drops it in `/Applications`). The
  bundle is a 6 KiB shim around the installed binary so Dock /
  Launchpad / ⌘-Tab pick up the proper icon via
  `Contents/Resources/plyterm.icns` + `Info.plist`.
- **Generated `assets/plyterm.icns`** — multi-size iconset produced from
  the SVG via `rsvg-convert` + `iconutil`. Shipped in release tarballs
  so end users can build the .app without a working svg toolchain.
- **`PLY_TERM_PROGRAM` env knob** (read by `plyd` on shell spawn).
  Defaults to `"ghostty"` so image-preview detection keeps working;
  setting it to `"plyterm"` (or anything non-ghostty) drops the
  Kitty hint env vars too. Lets users opt out when a shell's
  Ghostty-integration script gets in the way.
- **`--version` / `-V`** on every binary (`plyterm`, `plyd`, `ply-ai`).
  Release script smoke-tests them before tarballing.

### Changed

- `scripts/install.sh` runs `scripts/macapp.sh --install` on macOS by
  default — both fresh installs and `--upgrade` refreshes. Skip with
  `PLY_SKIP_MACAPP=1`.
- `scripts/release.sh` bundles `assets/plyterm.icns` + `scripts/macapp.sh`
  into the tarball alongside the existing payload.

### Fixed

- Resize chord arrow mapping was inverted relative to the divider
  naming convention. `⌘⇧← / →` now resizes side-by-side splits
  (`|`); `⌘⇧↑ / ↓` resizes stacked splits (`—`).
- Split-creation chord aligned with the help text + Ghostty
  convention: `⌘d` / `⌘i` create side-by-side; `⌘⇧d` / `⌘⇧i`
  create stacked.
- `⌘⇧Q` chord (clear-all-sessions) moved to `⌘⇧X` to dodge the
  macOS Log-Out global shortcut.

[0.1.1]: https://github.com/dhishumb/plyterm/releases/tag/v0.1.1

## [0.1.0] — 2026-05-19

Initial public release. Everything below is the surface area plyterm ships
with — the project has been iterated in private up to this point.

### Added — runtime

- **GPU rendering pipeline** (wgpu + glyphon, Bgra8UnormSrgb surface,
  cosmic-text Advanced shaping). Per-row buffer cache; rayon-parallel
  reshape with a thread-local FontSystem per worker. p95 ~60 ms on a
  76×302 maximised grid.
- **Multiplexer** — sessions, splits (horizontal / vertical), panes,
  named pane labels, named sessions, focus navigation (`⌘h/j/k/l`),
  resize chords (`⌘⇧← → ↑ ↓`). Sessions persist across daemon /
  client restarts via redb.
- **Vim-flavoured copy mode** — `⌘⇧K` to enter; `hjkl`/arrows,
  `v`/`Ctrl+v` visual modes, `y` yank, `d`/`t` selection-aware
  actions (delta diff staging / gtrash).
- **Finders** — `⌘p` file picker (built-in walker or `fd`),
  `⌘f` ripgrep with inline fuzzy refine, `⌘o` session picker,
  `⌘⇧p` command palette.
- **OSC 52 clipboard bridging** so nested apps that emit clipboard
  writes (neovim, tmux configs) land in the system clipboard.
- **Theme**: Dracula bg / Tokyo-Night ANSI / orange ember accent,
  reverse-video block cursor, configurable opacity.

### Added — Kitty graphics

- **APC pre-filter** (`ply-term`) that captures `\e_G…\e\\` payloads
  vte 0.13 would otherwise drop.
- **Phases 1–5**: decode pipeline (PNG / JPEG / RGB / RGBA + base64
  off-thread on a rayon worker), textured-quad render pipeline with
  alpha-blending and per-image bind groups, `r=` / `c=` cell sizing,
  `z=` ordering, `X=` / `Y=` sub-cell offsets, `a=p` place-by-id,
  `a=d` delete (`d=I`/`d=A`), `a=q` query → OK response, per-cell
  coverage so glyphs and bg rects don't overdraw images, 256 MiB
  LRU eviction.
- **XTVERSION** (`CSI > q`) response identifying as `ghostty
  <version>` so ratatui-image / yazi / kitten-style probes detect
  Kitty graphics. `TERM_PROGRAM=ghostty` + `KITTY_WINDOW_ID=plyterm`
  set on every shell spawn.

### Added — AI sidecar (`ply-ai`)

- New crate / binary that runs as a pane command.
- **Providers**: Ollama (default; model auto-picked from
  `/api/tags`), Anthropic (`/v1/messages` SSE), OpenAI-compatible
  (`/chat/completions` SSE).
- **`⌘i` toggle** — first press opens a sidecar (right split), second
  press closes it. `⌘⇧i` opens it below.
- **Selection-as-context** — a copy-mode selection rides into the
  sidecar via `PLY_AI_SEED`; the REPL prints it as captured
  context and combines it with the user's first prompt.
- **Per-ply-session history** at
  `~/.ply/ai_history/<session>.jsonl`. Resumes on reopen.
- **Slash commands**: `/models [name]`, `/reset`, `/q` · `/quit`
  · `/exit`, `/help`.
- **Plyterm-aware default system prompt** so questions like "what
  does ⌘i do?" get ply-specific answers.

### Added — daemon

- **Persistent state** under `~/.ply/state.redb` (layouts + replay
  ring buffers).
- **Protocol** (`postcard`) covers attach / split (with custom
  `cmd` + `env` for AI panes) / resize / rename / delete / clear-all.
- **`⌘⇧X`** chord wipes every session on the daemon and re-creates
  a fresh one under the attached name in a single round trip.

### Added — tooling

- `scripts/install.sh` — installs `plyterm`, `plyd`, `ply-ai` into
  `~/.local/bin` (or `$PREFIX/bin`) and seeds `~/.ply/`.
- `scripts/release.sh` — builds the workspace, stages a per-host-triple
  tarball, generates a SHA-256, optional `gh release upload`.

### Known limitations

- macOS launch occasionally hides the window through the maximize
  animation — by design (`with_visible(false)` + show-on-stable-size).
- No mouse-drag resize for split dividers yet — keyboard only.
- Multiplexer detection by some image-preview tools may still refuse
  inline graphics inside tmux/zellij when nested.

[0.1.0]: https://github.com/dhishumb/plyterm/releases/tag/v0.1.0
