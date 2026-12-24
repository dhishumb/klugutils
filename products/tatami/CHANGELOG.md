# Changelog

All notable changes to tatami will be documented here. Format adapted from
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); tatami follows
[semantic versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [3.3.0] — 2026-12-23

### Added

- **One key gives a window a workspace of its own.** "sometimes a new
  window will open and it for some reason does not open in a full view
  ... then i want to push it to its own screen it requires a lot of key
  presses. there should be something that i can press that will push it
  to its own workspace. name should not be needed as our default
  approach is app name." Before, it was `alt+shift+m`, typing a name and
  Enter. `alt+shift+w` (`tatami move-node-to-own-workspace`) now takes
  the focused window out of the workspace it is in and puts it alone on
  a workspace named after its app, found by the same rule as `new_window
  = "own-workspace"`: an empty `chrome` you made takes it, else a new
  `chrome`, then `chrome-2`, on the monitor the window is on. That
  workspace is shown at once with the window focused and filling it; a
  floating window (the "does not open in a full view" case) is tiled on
  the way, and one already alone is tiled where it is. The workspace it
  left is laid out again without it; a new one is not kept, so it goes
  when the window closes and the monitor shows the one before. Any
  other window already alone on its workspace stays put and the menu
  bar says so. Tatami's fullscreen becomes the one tile, and the app's
  own fullscreen is asked out and lands as a tile, as
  `move-node-to-workspace` takes them; a window that will not leave
  fullscreen stays and leaves no empty workspace behind. A minimised
  window is refused rather than given a tile. In `alt+o`,
  `ctrl+o` does the same for the highlighted window and the list stays
  open on it. The key help lists it under windows beside "move to a
  workspace" and in the own-workspace topic. `alt+shift+w` is a new
  binding of the preset: a config that binds it itself keeps its own.

## [3.2.0] — 2026-12-19

### Fixed

- Nothing the daemon keeps in memory is held for more than a day unused,
  and nothing grows without a bound. `tatamid` runs for weeks, and a few
  of its tables only ever grew:
  - A subscriber that stayed connected but stopped reading (a status bar
    that hung) had every event queued for it, without limit. Each
    subscriber now has room for 512 events; a full queue means the
    reader stopped, and it is closed with a line in the log. The stream
    ends cleanly, `tatami subscribe` exits 0 (a frame cut short by the
    close is no longer a `recv:` error), and the reader can subscribe
    again; the user guide shows the loop. A reader that hangs up is now
    let go at once, not at the next event of its topics.
  - A socket connection that sent nothing kept its thread for good. A
    request connection silent for 60 seconds is now closed, and at most
    64 connections are served at once.
  - macOS: a raise of a window that was already its app's key window
    echoes no focus event, and the echo Tatami waited for stayed waiting
    until it swallowed the user's own next focus of that window, however
    much later. An echo is now waited for one second, at most 32 at a
    time, and not at all once its window is gone.
  - macOS: the platform's table of windows kept an entry for every
    window Chromium and Electron closed without the destroy notification
    until the app quit, and one for every app ever asked about. A window
    the core forgets is now dropped from it at once, and an hourly sweep
    drops entries for windows the window server no longer lists and for
    processes that are gone.
  - Linux: every glyph the key sheet ever drew, and every fallback font
    it loaded for a character its own font lacks (a CJK window title
    loads tens of megabytes), stayed for the life of the session. Glyphs
    and fallback fonts unused for a day are released, at most 2048
    glyphs and 4 fallback fonts are kept, and a sheet not shown for a
    day lets go of its pixels. A released glyph is drawn again the same,
    in the same call.

  The sweep runs on the daemon's existing timer once an hour and changes
  nothing on screen.

## [3.1.3] - 2026-12-14

### Fixed

- A floating window stays floating across a hot swap and a restart.
  Tailscale's window floated (it called itself a dialog when it opened);
  a day later the hot swap to 3.1.2 asked it again, it now said it was an
  ordinary window, and the restore tiled it, alone on the 2560 monitor it
  could not fill. The saved layout now says when a float was settled
  (`stays`), and such a window floats again whatever it says of itself.
  Layouts saved before this release do not say so and keep the old rule
  (a saved float comes back a tile when the window says it is one), since
  layouts from before 1.0 recorded launch-time floats.
- Windows with a minimum or maximum size settle once and stay put.
  Tatami forgot every refused size after half a minute and asked again,
  so Podman and Tailscale side by side moved back and forth every half
  minute with nobody touching anything. A minimum the window resized to,
  or one shown by a window managed longer than half a minute, is now kept
  for as long as the window is open; only a new window that did not move
  at all (an app still launching) is asked once more.
- A window that cannot grow is no longer taken for one that cannot
  shrink. Asked for 2544 wide, Tailscale stopped at 1280; that was
  recorded as a minimum of 1280, so on the next monitor its neighbour was
  squeezed below its own minimum and the two overlapped. A window that
  stops well short of the size asked now has a maximum: it sits in the
  top-left corner of its tile, its neighbours take the space it cannot
  use, and it is never asked to grow past it. A small shortfall (a
  terminal rounding to whole cells) is not taken for a maximum.
- Drag a window to a size its learned limits ruled out (or its app
  resizes it there) and the limits are forgotten.

## [3.1.2] - 2026-12-11

### Added

- `config.example.toml`, beside your `config.toml`: every option of the
  installed Tatami with its default and a few words, rewritten by Tatami
  (the daemon at start, the installer on install and upgrade) whenever the
  template changes. Your `config.toml` is never rewritten for this.
  `tatami config-template --example` prints it.

### Changed

- The config template lists every key the parser takes: each `[[rules]]`
  key, `[keys] passthrough`, `extends`, and examples for modes. A test now
  fails when a new option is not in the template. The header gives the real
  path.

### Fixed

- The installer's migration of the old 2.0 starter `new_window` line wrote
  a line that then warned on every load. It writes `new_window = "ask"`.

## [3.1.1] - 2026-12-11

### Changed

- The line shown while Alt is held only lists keys you can press. The bare
  heading words (`windows`, `layout`, ...) are gone from the first screen; it
  is the mode chords, the overview chord and, where there is room, the
  everyday keys.
- Arrow keys that repeat what `h/j/k/l` do are left off the line. The full
  help (`alt+/`) and `tatami keys` still list them.

### Fixed

- The `more:` screen showed `alt+/ keys` twice.

## [3.1.0] - 2026-12-11

### Changed

- **Holding Alt shows one line, and help goes deeper only when you ask.** "drill-down grouped help, never more than a line." Holding Alt opened a sheet of every direct chord in columns, and a mode's sheet the same; on a laptop it was a wall of keys at the bottom of the screen. Now holding Alt shows one line: the modes and the overview by their chords, then the topics (`alt+m move  alt+r resize  alt+s service  alt+w workspaces  alt+o overview  windows  layout  workspaces  more  modes  alt+] next  alt+/ keys`). Still holding Alt, `]` steps to the next line, a topic's keys (`windows:  alt+h/j/k/l focus  alt+shift+h/j/k/l move  …`) and then each mode's, and `[` steps back. A mode's sheet is one line too (`move:  h/j/k/l move  H/J/K/L to monitor  n swap next  Esc back  alt+/ keys`), paged with `Tab`. A line too long for the screen goes on to a next page and says so (`... 1/3`): no key is cut or left out, at any width. `alt+]`/`alt+[` step only while the line is up and only because nothing is bound to them (else `alt+.`/`alt+,`, then `alt+'`/`alt+;`); every chord you have does what it did, the line up or not, and on Linux the two are grabbed only while the line is up.
- **`alt+/` opens on where you are, with the topics beside it.** The key help is now the layout every klugutils product shares: the topics down the left with their counts (Type, windows, layout, workspaces, more, modes, each mode, the overview, the chooser, own workspace, rules, in a terminal), one topic's keys beside them. It opens on the topic you are in: inside a mode, that mode's keys (`alt+/` in a mode that does not bind it now opens the help instead of being swallowed); from the overview, the overview's keys (it used to start a search there); from the chooser, the chooser's; else the everyday keys. `←`/`→` switch topic, typing filters every topic at once, `Esc` clears the text, a second `Esc` closes.
- **The overview's and the chooser's keys are one table each.** The overview's `?` list was written apart from the code that answers the keys, and had drifted: it did not say that `Space` starts a search, that `Tab`/`⇧Tab` move, that Backspace edits a search, that `⇧⌫` closes the window while searching, what `?` does, or that any other key closes the overview and goes on. Both lists, the help's overview and chooser topics and the keys themselves now come from one table, and a test sweeps every key and modifier to prove the two agree. The overview's last line is now `↑↓ move  Enter go  / search  ? keys  Esc close` (`ctrl+n`/`ctrl+r`/`ctrl+d` are in the `?` list); the chooser's `↑↓ move  Enter put it there  Esc keep  alt+/ keys`.

### Added

- **`tatami keys [--json|--tsv|--text] [query]`** prints every key, by topic, from your config (its `[keys]` changes applied), without the daemon: `--json` and `--tsv` are the export every klugutils product gives (keys, what, topic, section), for Pluck and scripts; a query narrows it as typing does on the sheet. Bare `tatami keys` still opens the help on screen. `tatami keymap` is unchanged.

## [3.0.0] - 2026-12-10

*Upgrading:* the default of `[workspaces] new_window` is now `"ask"`. To keep 2.1.0's behaviour (each window its own workspace, no question), set `new_window = "own-workspace"` under `[workspaces]` in `config.toml`; `"tile"` is unchanged. A config still holding the 1.14.0 starter's `new_window = "tile"` line, unedited, is taken as the new default, and the log says so.

### Changed

- **A new program asks where it goes, and its later windows join it (`new_window = "ask"`, the default).** "it almost feels like we should ask where the window should be placed and i can either place it on a chosen workspace or new workspace and it would split or take the whole screen." A program's first window is placed at once as before, on a workspace named after it, and a short list at the top of the monitor you are using asks where it goes: `keep: new workspace chrome`, each monitor's workspaces with the programs in them, and `new workspace on <monitor>` for the others. `↑`/`↓` (or `Tab`) and `Enter` moves it: into a workspace it tiles as a split beside what is there, and the workspace made for it goes; onto another monitor it takes the whole screen there. `Esc`, any other key (which goes on to the program: the keyboard is never held, and typing is not swallowed) or six seconds without a key keeps it. "if chrome is open and click on a link new window should go to where chrome was running": a later window of a running program now tiles in beside its window you used last, on that workspace, which is shown with the window focused, and nothing is asked; once all its windows are closed, the next is a first window again. A program that opens several windows at once (Zoom) gets one workspace and one question, the answer moves them all, and its windows coming and going do not close the question or restart its clock (a splash window replaced by the real one is asked about in its place; with no window of it left the question goes after two seconds). Another program's first window replaces the question, and the first program stays where it was put. Nothing is asked for half a minute after Tatami starts, while the screen is locked or settling, during a restore or a change of monitors, for a window a rule places, a dialog, a notification, or when an empty workspace you made with the program's name took it. On Linux the question's own keys are grabbed while it is up and other typing reaches the program without closing it; it goes by its timeout. `new_window = "own-workspace"` keeps 2.1.0's way (no question, `chrome-2` for a further window); `"tile"` is as before. The log says each question, why one was not asked, and its end (`ask: where does it go?`, `ask: no chooser; …`, `ask: chooser closed: …`).
- **A program's workspace opens on the monitor you are using.** "one thing that felt a little off when i was using things was how monitor was chosen on where to start." The workspace a new window got was made on the monitor the program opened it on, which macOS picks (often the laptop's, or where the program was last). It is now made on the monitor under the pointer, else the focused one: the monitor Tatami's keys act on. An empty workspace of the program's name you made, a rule's workspace and a restored layout's slot still win, and a window found at a start or a hot swap stays where it is. `new_window = "tile"` still tiles into the workspace shown where the window opened.

### Fixed

- **An empty workspace you made stays with the desk you made it on.** "it shows the 4 titles i created at work before we implemented the feature. they still show up at home ... these things are tied to profiles and i am not at work." Unplugging carried every workspace to the remaining monitor, and a desk's restore only adds and fills, so empty workspaces made at work came home and stayed; a start at home on work's `state.json` brought them too. Now, when the monitors become another desk, an empty workspace you made or named is left out of the new desk: it stays in the old desk's file and is back when you dock there again. A workspace with a window in it travels with the window, as before; the ones the config names (`persistent`, `app_workspaces`, a rule's) are the same on every desk; a restart, a hot swap, or a lock's monitors going and coming back on the same desk keep everything. The log's `desk change decided:` line names what was left with the desk. The four already carried home are ordinary empty workspaces here now and are not removed by this; delete them once (`alt+w` `d`, or `tatami delete-workspace <name>`).

## [2.1.0] - 2026-12-10

### Fixed

- **Notifications no longer become workspaces.** "i think notifications are becoming a workspace. when i dismiss them they leave a border." An app that draws its own notification (Teams', Chrome's) shows it as a standard window, which Tatami took for a program's window: it got a workspace of its own, you were taken there, and the toast was stretched to fill the screen. A window the window server keeps above ordinary windows (a notification, a palette, a window kept on top) is now left where its app put it: no workspace, no tile, nothing switched, under `new_window = "tile"` too. The log says so once per window (`not managed: the window is above the normal window layer …`, with the app, its subrole and its size, never the title). That the work Mac's toast is above the normal layer is inferred, not seen: should one still get a workspace, the log now says which app, subrole and size it was (below).
- **A window that goes leaves nothing on screen.** Two holes. The overview's outline (the border it draws around the highlighted window) and its list were drawn only on a key, so a window that went while `alt+o` was up (a notification dismissed, a window closed with `q`) stayed listed and outlined: a border around nothing. The list and the outline now follow windows as they come and go; the highlight stays on its line, or goes to the focused one when its window went. And a window minimised or put away by its app rather than closed (Teams' close button, a notification hidden for reuse) left its workspace shown and empty with the focus on the window nobody could see; now the focus goes on as for a close, and the monitor shows the workspace shown before, the emptied one waiting, hidden, for the window to come back (it shows again when you reach the window).

### Changed

- **A program's own workspace is named after it.** "the workspaces created just dont say the program name": they were `5`, `3`, `4`. Under `new_window = "own-workspace"` a new window's workspace is now called after its program, as one window each names them: `chrome` for Google Chrome, `code` for Visual Studio Code, `teams` for Microsoft Teams; a program's next window gets `chrome-2`, and so does another program of the same name. A further window of a running program still gets one of its own (joining the program's workspace was weighed and not taken: it would have parked a notification on a hidden workspace, out of sight). An empty workspace already called the program's name, made by hand or brought from another desk, takes the window instead of a new `chrome-2`, and stays when it empties as anything you made does; on another monitor the window goes there and that monitor shows it, as a rule with `follow` does. The shown workspace, when it holds nothing and Tatami made it (a monitor's first), takes the program's name rather than staying behind empty. A desk never saved is grouped by app into workspaces named the same way. `[workspaces] names` now names only what a spread makes, and nine own workspaces are no longer a limit. The log keeps a line a day for every new window: `own workspace: given` (the app, subrole, size, workspace and how) or `own workspace: declined` (and why: a rule, a dialog, a restore's slot).
- **The overview says which programs are where, and sets empty workspaces apart.** "the names on the screenshot are the ones i created at work which are just carried over here so its confusing." A collapsed monitor's workspace lines said `1 (2 windows)`; they now name the programs (`1  Google Chrome ×2, Plyterm`). On every monitor the workspaces with windows come first and the empty ones after them, dimmed and marked `(empty)`. Nothing you made is deleted.

## [2.0.0] - 2026-12-09

A major release: the default of `[workspaces] new_window` changed meaning (a new window used to tile into the visible workspace; now each program gets a workspace of its own), which the semver rule above counts as a config changing meaning.

*Upgrading:* nothing to run. The default of `new_window` is now `"own-workspace"`. To keep the old behaviour, set `new_window = "tile"` under `[workspaces]` in `config.toml`. A config still holding the old starter's `new_window = "tile"` line, unedited, is treated as the new default and the log warns once per load (`config: ... taken as the default ...`, with how to keep `tile`); any other `tile` is kept as chosen.

### Changed

- **Each program in its own workspace is the default (`[workspaces] new_window = "own-workspace"`).** A new window opens on a workspace of its own (the lowest free number, or the next of `[workspaces] names`) on the monitor it opened on, and you are taken there; a further window of a program already running gets one of its own too, as `own-workspace` always did. `alt+shift+m` and a workspace's name moves a window in beside others, where it tiles as a split. A rule (`tatami rule add <app>`, `app_workspaces`, `[[rules]]`) wins, and on the laptop's screen alone `one_window_each` still names the workspace after the app. `new_window = "tile"` turns it off. A `config.toml` written by 1.14.0 or before still has the starter's line `new_window = "tile"          # a new window joins the visible workspace; "own-workspace" gives it one of its own`; that line, unedited (spacing aside), was the default of the day rather than a choice, so it is taken as the new default and the log says so once per load (`config: … taken as the default …`, with how to keep `tile`). Any other `new_window = "tile"` is kept.
- **A workspace left empty goes.** When the shown workspace's last window closes or is moved away, its monitor shows another (where the window went, if on the same monitor; else the one shown before; else one with windows) and the empty one is gone, as one tatami made always went once left empty and hidden. It stays when you made or named it, when it is in `persistent`, when a rule or `app_workspaces` sends windows there (`gc` keeps these too now), when it holds a restore's placeholder, when it is its monitor's only workspace, or when there is nothing else to show. Nothing is renumbered: the other workspaces keep their names, and `tatami workspace 3` makes `3` again, empty, if it is gone. While the screen is locked or asleep, for 5 seconds after it returns, during a restore and while a change of monitors is being laid out again, nothing gives way (windows come and go then without anyone asking); the workspace goes once left. The log says it at info: `workspace: its last window went; showing another and letting it go`.
- **The key help says how it works in one place.** `alt+/` then `own` lists what each program in its own workspace does, how to turn it off, how to pin an app, and this keymap's keys to move a window to another workspace (`alt+shift+m`) and a workspace to another monitor (`alt+w` then an arrow); the short sheet's last line points to it. `config.toml`'s comment and the user guide's new section *Each program in its own workspace* say the same.

### Fixed

- **macOS: a lock or unlock is noticed even when its notification is not delivered.** A lock seen after the fact left the desk rearranged by the dark monitor's resync; an unlock never seen held screens and focus until a key. The lock and screen-saver notifications are now registered with `CFNotificationCenter` asking for immediate delivery (Tatami is an accessory app, never the active one, and a suspended delivery would wait for that; that this is what lost them is inferred, not proven). Detection no longer rests on them: every app scan (3 s) asks the system once whether the screen is locked, and a change no notification reported is taken as the lock or unlock, with a warning (`session: the system says locked though no lock was reported; taking it as locked`, and the same for unlocked). The screen saver starting and stopping, and the session being switched out and in (fast user switching), hold the desk as a lock does.
- **macOS: no overlapping windows after an unlock or a dock.** A window an app moved over another monitor at a dock or an unlock was taken for its app's own full screen and kept there, covering the tiles of a monitor it does not belong to; a window that refused a size, a parking or a move while the monitors resynced kept its give-up. Now only a window over the whole of its own workspace's monitor can be its app's full screen, a frame equal to the one before Tatami's own write is not, and after a session returns, after a change of monitors and after a desk restore, and again 3 seconds later when the apps have moved their windows, every give-up is forgotten and every visible workspace laid out again from the frames on screen (`layout: laid out again with every give-up forgotten`, with counts). An app's full screen taken up in calm (Ply's `Ctrl-Cmd-F`) and still covering its monitor is kept; one taken up while settling is asked again.
- **A window that will not hide is said once and minimised, not asked for ever.** A window that refused to be parked on a hidden workspace was asked again on every rescan, with a warning each time. Now the first refusal is a warning, the rest are quiet, the end is said with the count (`window hid after refusing to`, `tries=`), and after 4 refusals on a hidden workspace the window is minimised (`window would not hide; minimised it until its workspace is shown`) and un-minimised when its workspace is shown. A window that says it is minimised and stays on screen is asked to hide again, not minimised twice.
- **A desk restore is as strong as a profile restore.** Docking into a desk with a saved layout dropped every slot whose window macOS had not reported yet. It now rescans every app first, keeps the placeholder of a running app's window for `restore.timeout_s`, and says what it did: `desk change decided: …` (one window each, spread, own workspaces, the saved layout restored or none saved), `desk restored: its saved layout is in force; N slot(s) wait for a window of a running app`, and `desk restored: every slot filled or given up`.
- **The log keeps what happened to the desk for a day.** The info lines starting `session:`, `screens:`, `desk`, `layout:`, `profile`, `saved profile` and `restor…` are kept 24 hours like warnings, so a desk found wrong after a night can be explained; the rest is still trimmed to an hour.

## [1.14.0] - 2026-12-08

### Fixed

- **macOS: an unlock leaves the desk as it was locked.** After unlocking, a workspace was sometimes not the one left there (Teams in front, with Chrome hidden behind it), or the windows were spread as if the laptop had been undocked. Two things happen while the screen is locked and as it comes back: a monitor behind a dock goes dark and resyncs, so for a few seconds macOS reports the laptop's screen alone, which turned one window each on and spread every window; and apps raise their own windows as the session returns, which Tatami took as you reaching for a window on a hidden workspace and switched to it. Tatami now watches the lock and unlock (`com.apple.screenIsLocked` / `screenIsUnlocked`), sleep and wake, and the displays sleeping and waking. From the first of these until 5 seconds after the last coming back, a screen change is remembered and not acted on, a window coming to the front does not switch workspaces, and one window each cannot turn on. Then the screens are read once: if the monitors are the ones from before the lock, each shows the workspace it showed then (the shown one laid out again, the others parked) and the window that had the focus has it again, with no workspace switch; if they really changed (undocked while asleep), that is acted on as any monitor change is, one window each included. A screen report during the 5 seconds pushes the end to 2 seconds after it; a Tatami key ends the wait at once; a workspace you switch to with a command in the meantime is kept. If the unlock is never reported, the system is asked on the app scan whether the screen is still locked (after 10 seconds), and a sleep 10 seconds old on a clock that stops while the Mac sleeps is taken as over, so screens and focus are not held for good. The log says each step at info: `session: away`, `session: back; settling`, `session: settled; the monitors before and after` (with both lists), `session: put back what was shown before` (what was switched back and where the focus went). Linux is unchanged.

### Added

- **Apps by plain name get their own workspaces: `[workspaces] app_workspaces = ["zoom", "chrome", "ermine"]`.** "zoom goes on a zoom workspace, chrome on chrome, ermine on ermine." Each name is matched against the app's name as whole words in any case (`chrome` is Google Chrome, not Chromium; `zoom` is `zoom.us`), or as its bundle id. The first window of the app makes the workspace, named after the entry (`zoom`), on the monitor it opened on, quietly, and kept as one you made: it outlives the app, no spread splits it, and the app's later windows tile into it. A `[[rules]]` entry for the same app wins over the list.
- **A rule can name the app in plain words, and can take you along.** `[[rules]]` takes `app = "chrome"` (the same matching) beside `app_id` and the regexes, and `follow = true` shows the rule's workspace and focuses the new window, on whichever monitor the workspace is; without it a rule stays as quiet as before.
- **`tatami rule add <app> [--workspace <name>] [--follow]`, `tatami rule list`, `tatami rule remove <app>`.** They edit `config.toml` in place, its comments and layout kept: a plain `add zoom` goes into `app_workspaces`, one with another workspace or `--follow` becomes a `[[rules]]` block, and adding an app again replaces its rule. The result is checked by the same parser the daemon uses before it is written, a config that does not parse is never rewritten (the command says so and changes nothing), and the file is replaced in one step (a temporary file renamed over it), so a crash cannot leave half a config. The daemon reloads it as for any edit. `rule list` shows each rule and the running apps it matches; a name that matches two running apps (`chrome` for Google Chrome and Google Chrome Canary) is said there and once in the log.
- **`ctrl+p` in `alt+o` always opens the highlighted window's app on its workspace.** It writes the rule (`rule add`), says so on the sheet and leaves the list open; on a workspace named after the app it is a plain `app_workspaces` entry. Every plain letter but `q` picks a window in the list, so the key is a ctrl chord, as `ctrl+n`, `ctrl+r` and `ctrl+d` are. It is in `?`.
- **`alt+w` then an arrow moves the workspace shown here to the monitor that way.** `m` (the next monitor) is unchanged; the arrows are `move-workspace-to-monitor left|right|up|down`.

### Changed

- **The key help (`alt+/`) reads like the `?` list in `alt+o`.** "super convoluted", against "super nice" for the overview's `?`. It is now short plain headings (windows, layout, workspaces, more keys) over one column of rows, a key and what it does in plain words ("split: next window beside this one", not `split horizontal`), one action a row: `alt+b` and `alt+v`, `alt+d` and `alt+shift+d` each have their own. The four arrows show as `arrows`, and a second set of keys for the same thing is said after it (`move left / down / up / right (also alt+shift+arrows)`). The everyday keys that live in a mode read `alt+m then H/J/K/L`. Typing filters as before; every binding is then listed once, each mode's keys under `move keys (alt+m, then)` and so on, with the overview's keys, the rule commands and the terminal commands below. The short view is 31 lines, as before.
- **A rule makes its workspace** (the comments in `config.toml` still said it never does).

## [1.13.0] - 2026-12-07

### Added

- **`alt+shift+m` moves the window to a workspace by name, making it when the name is new.** "if i have 3 workspaces and i open chrome. it tiles on existing workspace. how do i move it to a new workspace creating and naming at the same time." It took `alt+shift+n` (a new workspace, which you are then on, without the window), `alt+o`, the window, `⇧Enter` and the name. `alt+shift+m` asks on the sheet under the pointer, `move Google Chrome to workspace: ▏`, with the workspaces listed below as you type (the same list as `⇧Enter` in `alt+o`). A name no workspace has heads the list (`new workspace web on Built-in Retina Display`), and `Enter` makes it, kept and on the window's monitor exactly as `alt+shift+n` would, and moves the window there; `↓` picks a listed one instead. Either way you go along: the workspace is shown and the window keeps the focus. `Esc` cancels with nothing changed, and a name that cannot be one is said on the first line. The command is `move-node-to-workspace --create [--focus-follows-window] [name]` (no name asks on the sheet), so it is bindable and works from `tatami`; without `--create`, AeroSpace's `move-node-to-workspace <name>` is unchanged. The key help's basics have a line for it ("move window to a workspace (new name makes one)").
- **On the laptop's screen alone, every new window gets a workspace of its own.** "tatami on just the laptop is just not good. cant it just create one workspace for each open window". A 14-inch screen split into a row of tiles is cramped where a big monitor is not. `[workspaces] one_window_each = "laptop"` (the default) is in force while the only monitor is the laptop's own panel (macOS: the system's built-in display; Linux: an output called `eDP…`, `LVDS…` or `DSI…`): each new tiled window opens on a new workspace named after its app (`chrome`, then `chrome-2`; `code` for Visual Studio Code) and you are taken there, as an app opening normally takes you to it. Its last window closing forgets the workspace and goes back to the one you were on before. Dialogs, floating windows and windows a rule floats stay on the workspace in front; a rule's workspace wins. To put two side by side, `alt+shift+m` one into the other's workspace: new windows and closes never undo it. When it turns on (a start with only the laptop screen, the last other monitor unplugged) the windows already open are spread the same way, except in workspaces you made or named, which stay whole; a restart with it already on spreads nothing, so a pair stays a pair (`state.json` gains `"one_window_each": true` while it is on, absent otherwise, so 1.12 reads the file as before and a layout from 1.12 is spread once). Plugging a monitor in turns it off for new windows and merges nothing back. `alt+w s` (`tatami spread-workspaces`) spreads the monitor you are on by hand. `"always"` does it on every monitor, `"never"` leaves new windows to `new_window` as before.

### Changed

- **A rule makes its workspace.** A rule tying an app to `web` did nothing until a workspace called `web` existed, so the first thing a new rule did was nothing. Now a new window of the app makes `web` when it is missing, on the monitor the window opened on, kept as one you made (it outlives the app and no spread splits it), as quietly as before: nothing is switched to and the focus stays. A window already open when Tatami starts is not a new window and stays where it is.
- **`⇧Enter` in `alt+o`: a new name makes the workspace, a part of a name no longer picks.** Typing `we` with `web` in the list moved the window to `web`; typing `chrome` with `chrome-dev` in the list moved it to `chrome-dev`, with no way to make `chrome`. The name typed now heads the list when no workspace has it (`Enter` makes it), and the workspaces it is part of are one `↓` away. The list's title says `move Code to workspace:` and an empty one says what typing does.
- **The key help's short view is 31 lines**, from 29, for the two lines above.

## [1.12.0] - 2026-12-06

### Changed

- **The key help (`alt+/`, `tatami keys`) opens short, with the basics first.** It listed every key of every mode at once, some 65 lines in two columns: "the help with alt would also need to be trimmed down", and "basic stuff should be very easy to find". It now opens at 29 lines in one column: what you can type, the shared keys (focus, move, resize, next / previous, fullscreen, now worded "fill the screen and back"), then a **basics** group in plain words (move window to another monitor, split side by side / stacked, flip a pair, balance sizes, switch layout: tiles, master and stack, accordion, float, the window and workspace list, new workspace), then the other chords, and each mode as one line with its count (`alt+m  move: 9 keys`). Typing still searches everything, the keys inside modes included, and shows them under their mode as before, so typing a mode's name lists its keys (the footer says so); clearing the text brings the short sheet back. The keys still come from the live keymap: a basic with nothing bound has no line, and a mode no chord reaches gets a `tatami mode <name>` line. The sheet has no selection, so there is no Enter-to-open on a mode line; Enter still closes. "please make sure all these help items are visible or searchable": a filter now also finds the overview's own keys (a group "in the alt+o list", from the same table its `?` shows, so the two cannot drift) and the workspace and monitor commands ("in a terminal": `tatami workspace-new`, `rename-workspace`, `delete-workspace`, `rename-monitor`), so typing `rename`, `new`, `delete`, `monitor` or `label` finds them; they are left out of the short sheet.
- **The overview's workspace keys are `ctrl+n`, `ctrl+r`, `ctrl+d`.** New, rename and delete were `+`, `=` and `-`: "why = that is so unintuitive. it should be r or something like that?" Plain `n`, `r` and `d` cannot be used: every letter but `q` is a window's letter in the list wherever the highlight is (with four windows open, `d` is the fourth), and while searching a letter is text. So the mnemonic keys are ctrl chords, which work in a search too and are delivered on macOS and X11 alike (the overview has the keyboard; other ctrl and cmd chords still go on as before). The footer shows them (`ctrl+n new  ctrl+r rename  ctrl+d delete`), and so do `?` and the key help. `+`, `=` and `-` keep working. `alt+w c`, `r` and `d` are unchanged.

### Added

- **Monitors can be named.** "can i rename monitors too?" A monitor showed under its own name (`DELL U2720Q`, `Built-in Retina Display`) and nothing else. `ctrl+r` (or `=`) on its header in the overview asks a name on the sheet (up to 32 letters, digits, spaces, `-`, `_`; one another monitor has is refused there; `Enter` on nothing gives the monitor its own name back), and `tatami rename-monitor [[monitor] name]` does it from a shell (the monitor by number, uuid, given or own name; `""` for its own back; with no words it asks on the sheet). The name is shown wherever the monitor is named: the overview, the menu bar's menu, the naming prompts and replies ("on Desk left"), `list-monitors`. The JSON keeps the own name where it was and adds the given one beside it (null when none): `list-workspaces --json` gains `monitor_given_name` next to `monitor_name`, `list-monitors --json` gains `given_name` next to `name`, so Pluck and older clients read what they read before. Names are kept by the monitor's uuid, the identity desks and restores already use, in `monitor-names.json` in the state folder (not in `state.json`, which a desk's own file replaces at a start and a start with restore off does not read), so a name survives a restart, a hot swap and an unplug. Two monitors of one model are named apart when the system tells them apart; when they report the same uuid, Tatami already numbered the second `<uuid>#2` left to right, so each takes its own name, but swapping their places swaps their names. There is no `alt+w` key for it: none free reads as "monitor" there. `focus-monitor <pattern>`, `[general] overview_monitor` and desk names still match and show the own name.

## [1.11.0] - 2026-12-06

### Changed

- **Named workspaces, one per monitor to start with.** Tatami started the way AeroSpace does, with `1`…`9` on every monitor behind `alt+1`…`alt+9`, which was ten workspaces to keep track of by number whether you used them or not: "i would like for default start point to be one workspace per monitor. i should have the ability to name it." A fresh start now has one workspace per monitor, called `1`, `2`… left to right, and a name is unique across the desk (a monitor no longer has its own `1`). `alt+shift+n` (or `alt+w c`, the menu's **New workspace…**, `tatami workspace-new [name]`) makes a workspace on the monitor under the pointer, shows it, and asks its name on the sheet (one word: letters, digits, `-`, `_`; a space types `-`; a name that is taken or not a name is said there and the sheet stays; `Esc` keeps the number it was given). `alt+w r` (**Rename workspace…**, `tatami rename-workspace [[old] new]`) renames one, `alt+w d` (`tatami delete-workspace [name]`) deletes one, which must be empty: one with windows is refused ("move or close them first"), and so is a monitor's only workspace. A workspace you made or named stays, empty or not, until you delete it; one Tatami made on its own (a monitor's first, a `workspace <new name>` from a script, a spread) goes when you leave it empty, as before. `tatami list-workspaces` says `kept` for the first kind.
- **`alt+o` and Pluck are how you switch; the numbered keys are gone.** "alt 1 to 9 would not work only way to switch would be using pluck or alt o." `alt+1`…`alt+9`, `alt+shift+1`…`9`, `alt+w 1`…`9` and `alt+m 1`…`9` are no longer bound, so those keys reach your apps. The overview lists every monitor's workspaces by name, also under a collapsed monitor (with each one's window count), and a workspace's line is something to pick: `Enter` shows it on its monitor and focuses what it had focused, resting on it peeks, `/` finds it by name. `+` makes a workspace on the highlighted monitor and asks its name, `=` renames the highlighted workspace (or the highlighted window's), `-` deletes it when empty. `⇧Enter` on a window moves it to a workspace picked by name: the list becomes the workspaces, typing narrows them, `Enter` moves the window there without following it, and a name no workspace has makes one on the window's monitor; this replaces `⇧1`…`⇧9`. `tatami workspace <name>` finds a workspace wherever it is and shows it on its own monitor, the pointer coming along. A config of your own that still binds `workspace 3` keeps working and means what it says: the workspace called `3` (an old layout's numbered workspaces keep their numbers, below), else a new one of that name on this monitor that goes when left empty; nothing is dropped or logged for it. An old `config.toml` with `names = ["1", …, "9"]` under `[workspaces]` is harmless: those are now only the names Tatami gives the workspaces it makes on its own, and `workspace next`/`prev` (`alt+w l`/`h`) walk the workspaces a monitor has, never making one.
- **App rules tie an app to a workspace by name.** "all my chrome windows would go in one workspace." A `[[rules]]` entry with `workspace = "web"` sends every new window of the app to the workspace called `web`, whichever monitor it is on, quietly: Tatami does not switch you there, and the window waits, parked, until you go to `web` (if the app itself brings the window to the front, its workspace is shown, as for any hidden window, so you never type into one you cannot see). With no workspace of that name the window stays where it opened; a rule never makes a workspace (it used to make `3` for `workspace = "3"`). Match on `app_id`, the bundle id on macOS (`com.google.Chrome`, see `tatami list-apps`) and the `WM_CLASS` class on Linux (`Google-chrome`, see `xprop WM_CLASS`), or `app_name_regex`/`title_regex` as before. A restore puts a window a saved layout has no slot for into its rule's workspace too. A rule naming something that cannot be a workspace name (`"my web"`) is reported when the config loads.
- **Unplugging moves a monitor's workspaces over whole.** Names are unique now, so a monitor that leaves hands its workspaces, same names and windows, to the remaining one, hidden there, and nothing merges; the one holding the window you were in is shown. `[desks] fewer_monitors = "spread"` (the default) still gives every tile of a workspace Tatami made on its own a workspace of its own when tiles arrive, as in 1.10.0, but a workspace you made or named stays whole (Chrome stays in `web`), is never the target of a spread, and its windows stay in it through a desk or profile restore that has no slot for them. A dock swap shows on each new monitor what the monitor it replaced showed. Plugging back in with the desk saved puts every workspace back on its own monitor by name.
- **Layouts from before named workspaces load.** `state.json`, desks, named and automatic profiles and a hot swap's handover from 1.10.0 are put right as they are restored, with nothing rewritten on disk: a workspace with windows keeps its number as its name; one another monitor already used is renamed to the lowest number no saved workspace has (a word gets `-2`); empty ones are dropped unless shown or `persistent`. A hot swap moves no window. `state.json` gains `"keep": true` on a workspace made or named by hand (absent otherwise, so 1.10.0 reads the file as before).
- **Pluck lists the workspaces too** (Pluck's changelog): by name, with their windows, `Enter` to show one, `Ctrl+m` to move a window to one by name. Its numbered `Ctrl+1`…`9` are gone with Tatami's. The CLI and the daemon speak the same protocol as 1.10.0 (no message changed shape; `list-workspaces --json` gains `kept` and `monitor_name`), so the installer's hot swap from 1.10.0 works as before.

- **`alt+/` is the key help, in the layout every klugutils product now shares.** It pinned the which-key sheet's top level: the Alt chords and nothing else, no mode's keys, nothing about what can be typed, and no way to look one up. It now opens a list built from the keymap when it opens (so it shows what is bound, the numbered workspaces included): first what you can type (this list's filter, the overview's `/` search, `tatami <command>`), then the keys every klugutils product has, worded the same in each and folded (`alt+h/j/k/l  focus window left / down / up / right`, `alt+1-9  go to workspace 1-9`; only the leader differs), then tatami's other chords and each mode's keys under its chord (`alt+w  workspaces`). Typed text filters it as you go (every word must match); Backspace edits; `Esc` clears the text, then closes; any Alt chord closes it and runs as usual. `tatami keys` opens it too. Holding Alt still shows the which-key sheet, and `alt+/` inside a mode still pins that mode's sheet.

## [1.10.0] - 2026-12-06

### Added

- **Unplugging monitors no longer piles their windows onto the laptop.** When a monitor left, its workspaces folded into the remaining monitor's same-named ones, so taking a laptop off a three-monitor desk put every split of all three into the laptop's workspaces, tiles too narrow to use, and closing windows was the only way out. Now, where the fold puts tiles from two monitors' workspaces into one, every tile on that monitor gets a workspace of its own (the one focused in each workspace stays put); when there are more tiles than free workspaces, each app gets one instead, and past the last workspace the rest share the visible one. Floating windows stay where they were, and the focused window's workspace is the one shown. On a desk with a saved layout, the windows it knows go back to their slots as before, and the ones opened since it was last used go to free workspaces instead of all into the visible one. A swap of one monitor for another, more monitors arriving, a lock and unlock, a start and a hot swap spread nothing. `[desks] fewer_monitors = "keep"` keeps the old fold.
- **`tatami desk spread`** does the same by hand for the monitor you are on: no workspace keeps more than one tile (by app when there are too many). Not bound to a key; bind it in `config.toml` if you want one.
- **Automatic profiles.** Every 15 minutes the layout is saved as a profile of its own, `auto/<date>-<time>` in UTC, when it changed since the last one; the newest 8 are kept, and a profile you named is never touched. The menu's Profiles section lists them under **Automatic** with their time, and `tatami profile list` after the named ones, marked `automatic`; `tatami profile restore auto/2026-12-04-2015` brings one back like any profile. `[profiles] auto_every_min` (0 turns it off) and `auto_keep` set the clock and the count.

### Fixed

- **A desk file that would not load is set aside once, and listing desks renames nothing.** Every listing of the saved desks (at start, on every dock and undock, `tatami desk list`) loaded each file and renamed one it could not read, so a bad file became `x.corrupt.json`, then `x.corrupt.corrupt.json` on the next listing, and so on; a set-aside file that did load was then listed as a desk of its own. A listing now only reads, skips a file set aside, and never renames anything; the load that is about to use a file still sets it aside, as `x.corrupt.json`, or `x.corrupt-2.json` rather than over an earlier one. Set-aside files are still forgotten after thirty days. Profiles set aside are no longer listed either.

- **macOS: Accessibility is granted once and stays granted.** tatamid was a bare binary in `~/.local/bin`, so macOS kept its grant by that path: when the row went stale (a new certificate, or a toggle that never took) System Settings went on showing tatamid switched on while the daemon said `Accessibility NOT granted`, `tccutil reset` could not clear a bare binary's row, and the only repair was − and + in System Settings and a restart, by hand. tatamid is now the executable of `Tatami.app` (bundle id `com.vgupta.tatami`, no Dock icon), with the CLI beside it in `Contents/MacOS` (signed `com.vgupta.tatami.cli`), installed in `/Applications`, or `~/Applications` where that isn't writable; `~/.local/bin/tatamid` and `tatami` are links into it, as Pluck's are, and the launchd agent runs the app's `tatamid`, never the link, and names the app (`AssociatedBundleIdentifiers`), so Login Items lists it as Tatami. macOS keeps the grant under the bundle id and the signature's requirement, so it holds across every update signed with the same certificate, and `klug privacy fix tatami` can reset a stale one by bundle id. Each install is staged as `.Tatami.app.new`, signed and verified, and renamed into place, keeping the one it replaced as `.Tatami.app.prev`; `scripts/install.sh --rollback` goes back to it (or, after the first install of the app, to the bare binaries kept as `~/.local/bin/.tatamid.prev` and `.tatami.prev`). The first install of the app points the agent at it and restarts tatamid through launchd (`quit` saves the layout and un-parks every window first, the new one puts them back): to macOS the app is new, so it asks for Accessibility once (switch Tatami on); an old `tatamid` entry left in the list is harmless and can be removed with −. Hot swaps after that are unchanged (launchd starts the new build from the same path). `TATAMI_NO_APP=1` installs the bare binaries as before. `scripts/app-test.sh` checks the installer and the app in scratch HOMEs, launchd faked.

## [1.9.0] - 2026-12-05

### Changed

- **Linux: the info sheet draws its numbers.** `alt+i` showed the info command's rows as lines of text, and a column of `34%` and `18.2 / 31.3 GiB` is slow to read at a glance. On Linux the sheet now has a header (the `host` row top left with its uptime under it, the `time` row top right), a bar for every value with a "used / total" pair or a percentage in it (the first pair counts, with or without units, mixed units such as `512M / 2G` converted; the value as printed beside the bar), in the accent colour, amber from 75 % and red from 90 %, a line of the last 60 values under the CPU and RAM bars, kept while the sheet is open and dropped when it closes, and every other row as text at the bottom, in two columns when two fit. The output the shipped `scripts/sysinfo.sh` has always printed reads this way unchanged; a third field on a row (`bar`, `history`, `plain`) says outright what it is, and the script now prints those hints, VRAM and GTT as rows of their own, and the date before the time. macOS shows the same rows as text, as before.
- **The info command runs once a second, one run at a time.** It ran `refresh_ms` (2000) after the last answer, so a command that took a while ran less often than asked, and opening the sheet again while a slow run was out started a second one beside it. The next run is now due `refresh_ms` after the last one started (never sooner than 250 ms after its answer), the default is 1000, and opening the sheet while a run is out waits for that run's answer instead of starting another; a run that never answers is given up after 15 s. The sheet reads at most 64 KB and 64 rows of output and cuts long lines, so a command that floods its output costs neither memory nor a stuck sheet, a command that fails without printing anything shows its exit status and the first line of its error instead of an empty sheet, and output that is not text is one line saying so instead of a screenful of boxes. A config that sets `refresh_ms` keeps its own value.

## [1.8.0] - 2026-12-05

### Changed

- **Tatami's folders are always under `~/.klugutils/data/tatami`.** `config/`, `state/` and `run/` there were used only once the folder existed, with `~/.config/tatami` (or `~/.tatami`), `~/.local/state/tatami` and `~/.tatami/run` as the fallbacks, which left machines half in one place and half in the other. Tatami no longer looks at the old folders to decide where its config, state and socket are (`TATAMI_CONFIG`, `TATAMI_STATE_DIR`, `TATAMI_SOCK` and `XDG_RUNTIME_DIR` still come first); when they were never moved, tatamid starts on the new, empty folder and logs once `tatami: your files are still in <old folder>; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.`.
- **`install.sh --migrate` has ended.** It refuses at once, changing nothing, and says `tatami: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.` Every other mode refuses the same way, changing nothing, while one of `~/.config/tatami`, `~/.local/state/tatami` and `~/.tatami` is a real folder and `~/.klugutils/data/tatami` is missing (`TATAMI_CONFIG` and `TATAMI_STATE_DIR` unset): that folder was never moved, and this build would not read it. `scripts/migrate-test.sh` checks the refusals in a scratch HOME in seconds, with no build.

## [1.7.3] - 2026-12-03

### Fixed

- **Linux: the mouse pointer shows over the desktop.** Under tatami the pointer was invisible wherever no window set one of its own (the bare desktop, the gaps between tiles, tatami's own sheet and pill): the root window's pointer is the window manager's to set, dwm sets the arrow at start, and tatami set none, which left the X server's default (nothing at all on Xorg 21). tatamid now puts the ordinary arrow on the root window every time it starts, a hot swap and a restart after a crash included, and a leader drag shows the move or the resize pointer, as dwm's do. It comes from the X server's own cursor font, so the pointer is the classic arrow rather than a desktop theme's. Should the server refuse it, the log says so and nothing else changes.
- **Linux: Ply opens from a key again.** `"alt+shift+enter" = "exec-and-forget ply-main"` opened nothing: tatami starts programs with their output going to its log file, and Ply takes a bare `ply` writing to a file for a script and refuses it, so the line needed a `>/dev/null 2>&1` that dwm never did. A program a key starts (and one started again to bring back a lost session) now finds its own pid in `TATAMI_LAUNCH_PID`, which Ply (from the release after 3.17.0) takes as a person's launch. What that program starts in turn inherits a pid that is not its own, so a script in a terminal tatami opened is still a script; `tatami exec-and-forget` sent from a shell sets no mark.
- **Linux: the keyboard comes back when a window that took it by itself goes.** A program may put the keyboard on its own window (Pluck's panel does, to be sure it has it). When that happened after tatami had focused another window, and the program then hid its window, the X server handed the keyboard to the desktop while `_NET_ACTIVE_WINDOW` still named tatami's window, and typing went nowhere until a click or a focus key: the end state of 1.7.2's open case (Pluck's panel closed with Esc). Whenever a window goes and leaves the keyboard on the desktop, tatami now gives it back to the window it holds focused.

## [1.7.2] - 2026-12-03

### Fixed

- **Linux: nothing is put over the lock screen.** A window that opened while the screen was locked or blanked (xscreensaver, i3lock, slock) was stacked above the locker, its contents there for whoever walked by, and the focus moved to it behind the lock. While another program holds the keyboard, tatami now moves no focus and stacks nothing above that program's screen-covering windows: the window goes right under them, and is raised and focused once the keyboard is free. The same holds for tatami's own key sheet, pill and outline. With no lock up nothing changes.
- **Linux: the keyboard goes back to the window underneath when a floating window closes.** After a dialog or a launcher's panel went, the focus was left on the root window and typing went nowhere until a focus key or a click. The window focused before it now takes the keyboard back, as under dwm. (One case is still open: Pluck's panel closed with Esc after typing into it.) macOS hands the focus on itself and is unchanged.
- **Linux: a config that does not load says so on screen.** At start (default keys are used) or on a reload (the last good config is kept) the status shows one line for 20 seconds; before, the only word was in a log file nobody had open.

## [1.7.1] - 2026-12-02

### Fixed

- **Linux: a window opened on a workspace with a fullscreen window is tiled beside it.** The fullscreen window leaves fullscreen first, so the newcomer is never covered again by the next relayout. Dialogs, windows going to another workspace or monitor, and windows that do not take the focus leave fullscreen alone. macOS is unchanged.
- **Linux: a `_NET_WM_STATE` request for the state a window already has is ignored** (no focus move, no second arrange).
- **Linux: a window whose `WM_HINTS` input flag is off is never given the keyboard**; the hint is read when the window is managed and on every change.

## [1.7.0] - 2026-11-25

### Fixed

- **A stuck tatamid no longer takes the keyboard and the mouse with
  it (Linux).** While a mode, the overview or a prompt is up, tatami
  holds the whole keyboard, and every click on a window waits for
  tatami to pass it on. If tatami's main thread got stuck (a command it
  waits for that never finishes, a bug), typing and clicking stayed
  dead until it came back, and X has no way out short of killing it.
  Now a watchdog thread notices a pass of the main loop running past a
  second and hands the keyboard and the click back to the apps, and
  any later click at once, for as long as it lasts; the log says so
  once. When tatami catches up, a mode still on has the keyboard
  again. Measured under Xvfb: keys reached the app 1.07 s after the
  main thread hung, a click 0.8 s after it was made (1.0 s into the
  hang), a later click in 42 ms.
- **SIGTERM always ends tatamid.** A stop signal only asked the main
  thread to shut down, so a stuck one ignored it and only `kill -9`
  worked. Now, if the main thread has not taken the signal up within
  2 s (or has not exited within 10 s, un-parking windows of hung
  apps), the daemon exits on its own, exit 0 as a quit does; a second
  signal exits at once. The last save and the un-park are lost, and
  the next start puts both right.
- **No command tatamid waits for can hang it.** The hot swap's check
  of the new `tatamid --version` and the start-at-login switch's
  `tatami service enable|disable` ran on the main thread with no
  limit; each is now killed after 5 s, like the info command already
  was.
- **A rolled-back `--migrate` puts the launchd agent back for sure
  (macOS).** The rollback takes the agent out and loads it again, but
  launchd lets go of an agent some time after `bootout` returns, and a
  `bootstrap` in that window fails; the installer only warned, and the
  Mac was left with no tatami now or at the next login. Now it waits
  for the agent to go, tries three times, checks with `launchctl print`
  and, if it is still not loaded, says so in red with the exact
  `launchctl bootstrap` command to run.

## [1.6.4] - 2026-11-25

### Fixed

- **An app's own full screen is left alone.** Ply 3.15.0 has a full
  screen of its own (Control-Command-F): the window loses its border
  and grows to the whole monitor, menu bar included, on the desktop's
  Space. That is not macOS's fullscreen, so tatami still took the
  window for an ordinary tile. It looked right until the next key;
  then tatami found the tile "out of its slot" and laid it out again,
  the position landed and the size was refused, and the full screen
  window sat 8 points off the corner while tatami retried the write
  every 9 seconds ("app errors on every frame write"). Now a tile
  whose app makes it cover its whole monitor (the monitor's full
  frame, not the area below the menu bar) is written nothing until it
  stops covering it: it keeps its place in the layout, the other tiles
  stay where they are, and the moment the app gives the window back
  its old size it is laid out in its slot again. A window tatami
  itself made the size of a monitor (one tile alone on a monitor with
  no menu bar and no gaps, or tatami's own `fullscreen` there) is not
  taken for one, and neither is a window the user drags. `tatami
  list-windows --json` reports such a window as `"kind":
  "app-fullscreen"`, and the log says so once when it goes in and once
  when it comes out.

## [1.6.3] - 2026-11-25

### Changed

- **The installer no longer says "the Accessibility grant will
  persist".** It said so without checking, and on 2026-11-24 the grant
  was gone after the install. It now points at `tatami ping`, which says
  whether Accessibility is granted, and under klug it says nothing:
  `klug update` checks the grant itself at the end of the run
  (`klug privacy status`, klug 0.6.0) and walks through the repair when
  it is missing.

## [1.6.2] - 2026-11-24

### Fixed

- **macOS: tatami can no longer hold the keyboard.** The key tap ran on
  the main thread, the same one that talks to other apps over
  Accessibility. Each of those calls can wait a full second on an app
  that does not answer, a frame write is several of them, and for all
  that time every keystroke on the Mac, in every app, waited in the tap
  (the log's `event tap disabled by macOS; re-enabling`, 62 times in one
  evening, is macOS giving up on it). After a restart, with the machine
  loaded and the Accessibility dialog a window that errors on every
  write, the whole system felt frozen. The tap now has a thread and a
  run loop of its own, at user-interactive priority. Its callback hands
  the key to the main thread and waits at most 50 ms for the answer; a
  healthy daemon answers in well under a millisecond. With no answer in
  time the key goes to the app untouched, and every key after it passes
  without waiting until the main thread is back, which logs how many
  keys went by. A key that passed this way is not acted on afterwards.
  So a busy tatami costs a binding that does not fire, never a keystroke
  that is late or lost.

## [1.6.1] - 2026-11-24

### Fixed

- **Paths into the old folders work after `--migrate`.** `install.sh
  --migrate` (1.6.0) moves `~/.config/tatami`, `~/.local/state/tatami`
  and `~/.tatami` into `~/.klugutils/data/tatami` and removes them, so a
  path the config named inside one of them named nothing afterwards: on
  megabox `[info] command = "~/.config/tatami/sysinfo.sh"`, and alt+i
  would have shown an error. The migrate now points every such path in
  the moved `config.toml` at the same file in the new folder (`tatami
  rewrite-old-paths`, from the new build, before the rename), in the
  spelling it was written in (`~/…`, `$HOME/…`, `${HOME}/…`,
  `$XDG_CONFIG_HOME/…`, absolute), only inside strings, keeping the
  rest of each line and its comment; it prints one line per path, keeps
  the original beside it as `config.toml.pre-1.6.1`, checks that only
  the lines it named changed, and checks the moved files again with the
  original standing in for the rewritten one. A rollback puts the
  original back first (the file itself, byte for byte). A config that is
  a link is left alone. And tatamid itself, about to run an `exec`, the
  info command or a preset path that names a missing file in an old
  folder whose counterpart in the new one exists, uses that and logs it
  once, so a config restored from a backup or copied from a machine that
  has not migrated still works.
- **A rollback no longer leaves an empty `keymaps/`** in the old config
  folder: the folders the migrate made inside the moved ones are removed
  before they move back.
- **macOS: a hot swap ends with a tatamid that launchd started.** After
  an upgrade from a terminal the running daemon could be one that
  launchd did not start (`tatamid --adopt …`, parent pid 1, while
  `launchctl print` called the agent "not running"). macOS charges a
  process's Accessibility to the process responsible for it, which a
  child inherits and keeps after it is reparented, so that daemon was
  the terminal's: the grant ticked for tatamid did not apply, and ticking
  it again changed nothing. Now the old daemon never starts the new one
  on macOS: it writes the handoff, gives up the socket and runs
  `launchctl kickstart -k gui/<uid>/com.vgupta.tatami`; the tatamid
  launchd starts finds the handoff at its fixed path (no `--adopt`, the
  agent's arguments being fixed) and takes it only when it is under 30 s
  old. When launchd ran the old one, `-k` stops it and it exits without
  un-parking anything; when it did not, it exits on the new one's `ok`.
  Without a loaded agent the daemon refuses to swap and keeps serving.
  `tatami hot-swap` loads an agent that is on disk but not loaded first,
  and with no daemon running has launchd start one. The installer never
  starts tatamid from the terminal any more (only with
  `TATAMI_NO_SERVICE=1`, and it says what that costs); a daemon from
  before 1.6.1, which would spawn its successor itself, is restarted
  through launchd instead (`tatami quit`, `launchctl kickstart`); and a
  tatamid running beside a loaded agent that launchd calls "not running"
  is moved under launchd even when its binary is unchanged. With no
  agent loaded the running daemon is left as it is, with the way to move
  it under launchd. `scripts/launchd-swap-test.sh` checks the installer
  against a fake launchd.

## [1.6.0] - 2026-11-24

### Linux window manager

On Linux tatami is now the window manager itself, in dwm's place: the
same reactor, layouts, keys, sheet, overview, profiles and desks as on
macOS, over X11 instead of Accessibility. It was built on a branch of
1.3.6 (`linux-x11`) and is merged here onto 1.5.0, so the Linux window
manager has 1.4.0's one folder and 1.5.0's tiles that do not overlap
too, and the Mac keeps all of both.

### Added

- **Linux, on X11.** tatami was macOS only: every crate but one was
  already free of macOS types, and that one could not build anywhere
  else. A new backend crate, `tatami-x11`, implements the same
  `Platform` trait on x11rb (pure Rust, no Xlib, no `unsafe`), so the
  same reactor, commands, config, keymap, sheet, overview, profiles and
  hot swap run as a non-reparenting X window manager in dwm's place
  (`exec tatamid` from `~/.xinitrc`). Bound chords are passive key grabs,
  the leader held alone is read from XKB, and a mode, the overview or a
  prompt grabs the keyboard; the reactor says which through a new
  `Platform::set_key_scope`. A hidden workspace's windows are unmapped
  rather than parked in a corner. Clicks focus, `_NET_ACTIVE_WINDOW` is
  honoured (a launcher can raise a window on a hidden workspace), an
  app's own fullscreen fills the monitor without gaps or border, dialogs
  and fixed-size windows float, and monitors are known by their EDID.
  With the leader held, the left button drags a window and the right
  button resizes it; a float stays where it is put and a tile swaps or
  snaps back, as on macOS (`set_key_scope` passes the leader along).
  The sheet is drawn with fontdue into an ARGB window. With no menu bar,
  the status text goes to the root window's name and to a pill at the
  bottom of the monitor that is up only during a sticky mode (or a
  failure message) and for a moment after a workspace switch. A hot swap
  is an `exec` there, since two window managers cannot hold one display.
  `scripts/smoke-x11.sh` checks all of it in a headless server. Not
  there yet: `[border]` and font options, and `tatami service` (the X
  session starts the daemon).
- **An X server crash costs one login.** When the server dies it takes
  every window with it, and the saved layout used to be all that was
  left. The X11 backend now keeps the command line of every process
  that has a window (`x11-commands` in the state directory), so the
  restore tatami already does after a restart can start them again: by
  window class, one command per process, each window back on its
  workspace as it appears. `tatami quit` ends the session on purpose
  and leaves a mark, so the next start brings nothing back.
  `restore.ignore` and `restore.launch_apps` apply as on macOS.
- **`info` (`alt+i`): something to read, then gone.** A desk with no
  bar and no panel has nowhere to show the time, the load or the
  network, and a panel that is always there is exactly what was not
  wanted. `info` runs the command under `[info] command` and shows its
  output on the sheet, one `label<TAB>value` line per row, again every
  `refresh_ms` while it is open; any key closes it. tatami collects no
  statistics itself: `scripts/sysinfo.sh` is a starting point for Linux.
- **`scripts/install.sh` on Linux.** It builds and installs `tatamid`
  and `tatami` into `~/.local/bin` and seeds the config; no launchd, no
  signing, and it never starts the window manager (`~/.xinitrc` does).
  A running tatamid there is the X session, and stopping it closes
  every window, so the installer never stops or kills it: one from
  1.6.0 on is swapped in place (`tatami hot-swap`, an exec: same pid,
  every window where it was), found by the file it was started from
  and reached through the socket settings in its own environment, so an
  install from ssh works. One that cannot swap (older, or a swap that
  fails) keeps running; the binaries are installed, the way to switch
  is printed (`alt+s u`, or one new login), and the script exits 75,
  which klug reads as waiting. `--migrate` under a running one moves
  nothing and exits 75 with the steps (one login on another window
  manager), since its folders cannot move under it; otherwise it moves
  `~/.config/tatami` (and `~/.tatami`, `~/.local/state/tatami`) into
  `~/.klugutils/data/tatami` as on macOS. `scripts/install-x11-test.sh`
  runs all of this against a scratch window manager on its own Xvfb;
  `scripts/migrate-test.sh` now runs on Linux too.
- **No overlap on Linux, from the first layout.** 1.5.0 water-fills a
  row around a window's minimum, but learns the minimum from a write
  the window refused, 800 ms later, and forgets it every 30 s to ask
  again (an app's minimum can change on macOS). On X11 the window
  manager itself holds a window to its `WM_NORMAL_HINTS` minimum, so the
  neighbour was covered until the late look, and again for a moment
  every half minute. The platform now declares a minimum it knows
  (`Platform::min_size`); the layout plans with it from the first
  write, never forgets it, and checks its writes once. macOS declares
  none and learns as before.

### Fixed

- **Programs started with `exec-and-forget` no longer leave a zombie
  behind.** The daemon started them and never waited; under launchd
  that went unnoticed, but as a session's window manager it would have
  collected one per program ever launched. The shell now backgrounds
  the command and exits, so the command belongs to init.
- **`quit` is answered before the daemon goes.** The reply was written
  by a connection thread the exiting process could overtake, and the
  CLI then reported a closed connection for a quit that had worked.
- **X11: an accordion no longer trades the focus back and forth for
  ever.** Every raise the core asked for came back as a focus event, and
  two of those in one batch had each answer the other without end: the
  daemon and the X server spun, and nothing else got a turn. A focus the
  core asked for is no longer reported back to it, and an accordion's
  stacking order is set without moving the focus at all.
- **Linux: reloading the config no longer sets off another reload.**
  inotify reports a file being read, so one reload caused the next every
  150 ms. The watcher now reloads only when the files changed.
- **A binding's `exec-and-forget` keeps its quotes.** The shell text of a
  config binding lost its quotes on the way to the shell, so
  `open -a "Google Chrome"` asked for an app named `Google`, and a quoted
  `'#222222'` became a comment. It now reaches the shell as written.
- **Linux: a hot swap after an install works.** The daemon swaps to the
  file it was started from, and Linux names that file
  `<path> (deleted)` once an install has put a new one at the path; the
  swap ran a file that does not exist, failed, and the old daemon went
  on. It now runs the file at the path, which is the new build.
- **X11: only the user's drag swaps tiles.** 1.5.0 swaps a tile that
  moved only while a mouse button is held; on X11 that is tatami's own
  Alt-drag, so the X11 backend answers "held" for exactly that.
- **The installer's checks work without `shasum`.** Arch has only
  `sha256sum`: every build counted as changed, and `--migrate`'s
  before-and-after check compared two empty lists and always passed.
  A config line moved to a new default used BSD `sed -i ''`, which GNU
  sed takes for a script.
- **A test that read the log failed one run in three.** With a single
  tracing dispatcher registered, a parallel test's thread could cache
  "never log" for a line the test waited for. Nothing tatami does
  changed.

## [1.5.0] - 2026-11-24

### Changed

- **Tiles no longer overlap; a minimum shrinks the neighbours instead.**
  Outlook as master with Teams over Zoom in the stack overlapped on a
  wide monitor: a window with a minimum width kept it, and its
  neighbours kept their full share and were covered. A row now
  water-fills: a child with a known minimum gets it, and the others
  share what is left by weight, each down to its own minimum. Tiles
  overlap only when the minimums alone do not fit, and then evenly and
  on screen, as before. A resize still wins: a tile the user grew keeps
  its grown size first, and only the default-weight tiles give way, so
  growing a tile beside two with minimums is never capped.
- **A master and stack whose minimums do not fit overlap on screen.**
  The stack got what the master left, even below its own minimum, and
  its window kept that minimum and ran off the monitor. Each side now
  keeps its minimum, the master from the leading edge and the stack to
  the trailing one, and the side with the focused window is on top.
  While both fit, both keep their minimums, as before.
- **Warnings stay in the log for a day, like errors.** "window refuses
  its frame" and the other warnings a tile out of place leaves were cut
  after an hour, so an overlap at work had no trace by the time anyone
  looked. Info and debug lines still go after an hour.

### Fixed

- **A slow app no longer gets a false minimum.** Teams, Zoom and a busy
  Outlook move a window at once and resize it a few hundred
  milliseconds later. The second read-back, 130 ms in, compared against
  a frame a move echo had already changed, saw the old size twice and
  took it for a minimum; the layout then made room for a size the
  window was about to leave. The check now compares with the frame from
  before the write, takes one more look 800 ms after the first write
  before deciding, and a window whose size landed but whose position
  did not is never taken to have a minimum.
- **A window with a known minimum is checked after every write.** Its
  writes were not read back at all, so one its app dropped stood as
  done: every later layout skipped the window and it covered its new
  neighbour until the minimum expired, and the expiry did not clear it
  either. Each write is now checked once (no retries, so no stutter),
  the expectation is cleared when the minimum expires, and a window
  whose minimum is in one dimension only is compared per dimension:
  its own move echo had looked like the user dragging it.
- **A tile out of its slot is put back by the 3-second sweep.** An app
  that resizes its own window sometimes sends no event, and tatami
  believed the window was where it had put it. The sweep now compares
  the window server's frame of every tile on show with its slot and
  lays the workspace out again when they differ, unless a write or a
  drag is pending. A window that ignores writes is asked twice, not for
  ever.
- **An app resizing its own tile no longer swaps it with a neighbour.**
  A frame change tatami did not ask for was taken for a drag, and a
  window whose centre ended over another tile swapped places with it.
  Only a change made while a mouse button is held is a drag now; an
  app's own resize is laid out again in its slot.
- **A window whose app errored until tatami gave up lands later.** After
  7.5 s of errors the window was left where it was until something
  else laid its workspace out. Its next frame or focus event, or the
  next sweep, now lays it out, so a window that becomes ready late
  still lands in its slot.

## [1.4.0] - 2026-11-20

### Added

- **One folder for everything, `~/.klugutils/data/tatami`.** tatami
  kept its files in three places: the config in `~/.config/tatami`,
  the layout, profiles, desks and log in `~/.local/state/tatami`, and
  the socket in `~/.tatami/run`. klugutils gives every product one
  folder, so once `~/.klugutils/data/tatami` exists (`$KLUG_HOME` moves
  it) tatami reads `config/`, `state/` and `run/sock` there. Until then
  it reads the old folders exactly as before. `TATAMI_CONFIG`,
  `TATAMI_STATE_DIR`, `TATAMI_SOCK` and `XDG_RUNTIME_DIR` still win.
  The rules live in klugutils' `klug-paths` crate, which Pluck uses to
  find the socket too.
- **`scripts/install.sh --migrate`** moves the three folders in, once
  (`klug migrate` runs it): it builds first, stops tatamid (the layout
  is saved), moves the folders (an only `~/.tatami/config.toml` joins
  `config/`), checks every file arrived unchanged, installs, points the
  launchd agent's log at `state/log/`, starts tatamid and checks it
  answers on the new socket and loaded `state.json`. Any failure moves
  everything back, restores the binaries and the agent, starts the old
  daemon and exits non-zero with the reason. Run again, it is
  `--upgrade`. `scripts/migrate-test.sh` runs it in a scratch HOME,
  with failures injected (`KLUG_MIGRATE_FAIL_AFTER=rename|install`).
- **`tatami paths`** prints where this binary finds the config,
  keymaps, state, log and socket. `tatami service write-plist` writes
  the launchd agent's plist without loading it (the migrate's step).

### Changed

- **The signing identity is klugutils' when the Mac has it.** With no
  `TATAMI_CODESIGN_CERT`, the installer signs with `SIGN_IDENTITY`,
  else `klugutils-codesign` when it exists, else `tatami-codesign` as
  before. macOS ties the Accessibility grant to the signature, so the
  first install under the new identity loses it once; the installer
  says so, and tatamid has to be ticked again.
- **`KLUG_SCRATCH=1`** makes the installer safe in a scratch HOME:
  ad-hoc signing, no certificate, no launchctl, no pgrep or pkill, and
  tatamid is not started (it would manage the real desktop).

## [1.3.7] - 2026-11-19

### Changed

- **The build is quiet on Rust 1.100.** Cargo 1.100 warns about
  dependencies a crate declares and never uses; `anyhow` (CLI and
  daemon) and `dispatch2` (daemon and platform) were declared and used
  nowhere. They are gone from the manifests. Nothing tatami does
  changes.

## [1.3.6] - 2026-11-12

### Fixed

- **A window left in front of the workspace switched to is hidden
  within three seconds.** Switching from Chrome's workspace to one with
  two tiles sometimes showed one tile raised and Chrome still covering
  the other. Everything tatami knew about a window's place came from
  its app: the write that answered success, the frame read back after
  it, the move events. An app that reports a move it did not make, or
  moves a window back without an event, was believed until the next
  switch. The 3-second sweep now takes the window server's own frame
  for every window: one on screen whose workspace is hidden, or parked
  while its workspace shows, has that workspace laid out again, and
  the log says so (`window is not where its app said`), with both
  frames, the first time the two disagree.
- **Windows in macOS fullscreen survive a profile and a change of
  desk.** A window in native fullscreen is on no workspace tree, so a
  saved profile or desk had never heard of it, a restore left it on a
  Space of its own, and after undocking that Space was somewhere only
  Mission Control found (Ermine and plyterm, fullscreen at work, every
  evening at home). Such a window is now saved as a tile of its
  workspace. `profile restore`, and any change of monitors, asks every
  fullscreen window back onto the desktop and keeps its saved pane for
  it until it arrives; one with no saved pane joins its workspace as a
  tile. Behind a lock, where no window answers, it is asked again
  every three seconds until it does. Fullscreen is not put back: the
  window is where the layout says, and the app's own key takes it
  fullscreen again. A start or a hot swap moves nothing, and leaves
  fullscreen windows as they are.

## [1.3.5] - 2026-11-09

### Fixed

- **A restored split no longer collapses after a minute.** Outlook can
  show its Inbox again without saying a window was created, and tatami
  never looked for one it had not been told about: a profile restore
  kept the Inbox's pane waiting, gave up when `restore.timeout_s` ran
  out, and Teams took the whole monitor. A restore now asks every app
  for its windows before matching, and a window put away and shown again
  during a restore (Teams' close button) takes its saved pane instead of
  joining after the focused window.
- **A window nobody announced is managed.** Besides a missing create
  event, a window on the desktop is invisible to a scan made while a
  fullscreen Space is in front (macOS lists a Space's windows only while
  it is shown), so after a hot swap from a fullscreen app the desktop's
  windows stayed unmanaged, and no key reached them. The 3-second sweep
  of the window server's list now notices a window on screen that tatami
  does not manage and asks its app about it, once per window.
- **Going back to a fullscreen window brings it back.** From an app in
  macOS fullscreen, `alt+<n>` to another workspace worked, but coming
  back raised the workspace's tiles and left the fullscreen window on
  its Space, reachable only with the mouse. A workspace now remembers
  that its fullscreen window was the one in use and raises it on return.
- **A fullscreen window can be moved to another workspace.**
  `alt+shift+<n>` only renamed its workspace and nothing on screen
  changed; often it moved a different window, because bringing an app
  forward to its fullscreen Space was taken as focus on the window left
  behind (for the third of a second the Space takes to slide in, the
  window server still has that one in front). The activated app is now
  asked for its focused window first, and moving a fullscreen window
  takes it out of fullscreen onto the workspace as a tile.

## [1.3.4] - 2026-11-05

### Changed

- **Errors and panics stay in the log for a day.** With every line cut
  after an hour, a failure overnight left nothing to look at in the
  morning. Error lines, and a panic with its message and backtrace, are
  now kept 24 hours; everything else still goes after one. A panic is
  written as a timestamped error line first, so it can be dated.

## [1.3.3] - 2026-11-05

### Security

- **The log keeps the last hour.** It grew for as long as tatami ran
  (weeks, here), and even without titles a long log is a record of
  which apps were in use when. The daemon now cuts lines older than an
  hour, on start and every 5 minutes. The file is also plain text now:
  colour codes are written only to a terminal, so `grep` works on it.
- **A new signing key is for codesign only.** `install.sh` imported the
  `tatami-codesign` key with `-A`, which lets every app on the Mac sign
  with it without asking; whatever that identity signs gets tatami's
  Accessibility grant. A new identity is now usable by `codesign` alone,
  which asks once on the first signing ("Always Allow"). An existing
  identity is left as it is, so the grant still matches; narrow its key
  once in Keychain Access (`docs/CODE_SIGNING.md`, "Narrowing an older
  key"). The installer does not check for it, since reading a key's
  access list means dumping the whole keychain.

## [1.3.2] - 2026-11-05

### Security

- **Window titles are out of the log.** Lines about a window named it
  by its title, and a title is a document name, a URL or a mail
  subject, so the log had become a record of what was open all day. A
  window is now named by its app's bundle id and its window number. A
  trace log no longer records keys passed through to apps (only chords
  tatami swallowed), and a failed `exec` no longer logs its command
  line.
- **tatami's files are the user's alone.** Its state, config, log and
  socket directories were `0755` and its files (the log, `config.toml`,
  `swap-status`) `0644`, readable by any other account on the Mac.
  Directories are now made `0700` and files `0600`, and the daemon
  tightens what an older install left on every start.
  `docs/security.md` lists what tatami keeps, what it reads through
  Accessibility, and every way data leaves it (no network, ever).
- Dependencies updated (toml 1, nix 0.31, dirs 7, signal-hook 0.4);
  `scripts/audit.sh` (RustSec) is a release gate and passes clean.

### Fixed

- **Keys work again while an app is in macOS fullscreen, and its window
  leaves no hole.** tatami looked for a green-button fullscreen window
  in its app's window list, and macOS leaves a window that sits on its
  own fullscreen Space out of that list. The window was never seen as
  fullscreen: it stayed a tile the size of the whole monitor, an empty
  hole on the desktop with the other tiles squeezed beside it, and the
  keys acted on that layout behind the fullscreen app. tatami now asks
  the window itself, when its frame changes and on every 3 s rescan.
  From a fullscreen window a direction key goes back to its workspace's
  tiles, and `alt+<n>` for the workspace behind it brings the desktop
  back.
- **A hidden window no longer holds an empty pane.** An app hidden with
  Cmd-H, or a Teams window "closed" to the background, still exists, so
  it kept its tile: a pane nobody could see into. Off screen on two
  rescans in a row (3 s apart), such a window now leaves the layout,
  the way a minimized one does, and gets its pane back when it is shown
  or focused again. Windows behind a fullscreen app, or around a screen
  lock, are off screen too and are left alone. `tatami list-windows`
  marks such a window `hidden` (`"hidden": true` in `--json`).
- **Switching workspaces no longer leaves a window in front.** Hiding a
  workspace moves its windows into a corner, and the move was taken as
  done whatever the app did with it. An app that ignored or errored on
  that one write stayed on screen over the workspace you
  switched to, until you switched away and back. A hide that does not
  land is now written again, like any other frame, and checked even for
  a window with a known minimum size.

## [1.3.1] - 2026-10-24

### Fixed

- **Reminders and prompts float instead of taking a pane.** An Outlook
  reminder, a permissions prompt, a settings window: standard windows
  by subrole, so each one tiled and pushed the layout around. A window
  that says it is a dialog, modal or fixed-size with its zoom button
  greyed out, now floats. Only the window's own word counts: an app
  still launching that answers nothing about its buttons tiles as
  always, and a window floated on its word is asked again for ten
  seconds and tiled the moment it describes itself as a normal window,
  so nothing can get stuck floating the way launch-time floats once
  did. A rule that names the window overrides this either way.

## [1.3.0] - 2026-10-23

### Added

- **Picture in Picture floats.** Every Chromium browser's video popout
  is a standard window with that title, and it was tiled: half a
  screen for a video. A built-in rule floats it; your own rules still
  come first.

### Fixed

- **A window Chrome or an Electron app closed is no longer a ghost.**
  Chromium does not always send the "window destroyed" notification,
  so a closed Bruno or Chrome window could keep its tile, half a screen
  of nothing that the keys still moved around. Every 3 s the window
  server, which needs no Accessibility and is not blinded by a lock, is
  asked which windows exist, and a managed one it no longer lists is
  forgotten. A list with none of tatami's windows in it is ignored
  rather than believed.

## [1.2.0] - 2026-10-23

### Changed

- **A new window no longer takes the master.** With `attach = "master"`
  as the default, anything that opened a window, a test suite opening
  files in TextEdit, a link opening in the browser, became the master
  and pushed yours aside. The default is `attach = "stack"`: a new
  window goes to the top of the stack and the master stays yours.
  `alt+shift+h` on a stack window still makes it the master, and
  `attach = "master"` under `[layout]` brings dwm's own habit back. The
  installer moves a template-default line along.

### Fixed

- **A lock and unlock no longer loses windows.** macOS reports screen
  changes around a lock, with no screens and then the same ones as
  before, while every window's Accessibility element is still invalid.
  Each one ran a full layout, every write failed with "no window", and
  that answer was taken as the window closed: it was dropped from the
  layout and saved that way, and came back on screen unmanaged behind
  whatever workspace was showing, missing from `list-windows`, the
  keys dead to it. A screen change that reports nothing, or exactly
  the monitors already known, now does nothing at all; and a failed
  write or raise of tatami's own is retried, never proof that a window
  is gone. Only a destroy event, a dead process, or a close you asked
  for forgets one.
- **Only a key moves the pointer.** With `mouse_follows_focus` on, every
  focus macOS reported dragged the pointer to that window's monitor,
  including windows that appeared on their own and a close handing
  focus on, so a test opening files on the big monitor kept taking the
  cursor away. The pointer now follows the focus keys and overview
  picks only, as the option says.

## [1.1.0] - 2026-10-22

dwm's shape by default, desks that look after themselves, and a week of
fixes from two Macs on docks: a new window is always a tile, ghosts and
old floats cannot come back, and nothing tatami does can wake an app
you closed.

### Changed

- **Old layouts convert to the dwm shape on restore.** Every desk and
  profile filed before the master default is a flat row of tiles, and a
  restore kept it, so a docked monitor came up as three vertical panes.
  With a master layout as the default, a saved workspace that is a
  plain row comes back as master and stack. Nested layouts, and a tiles
  default, are restored exactly as saved. Upgrading at work therefore
  needs nothing beyond the upgrade.
- **`alt+d` always gives the dwm shape.** It cycled master left, then
  master on top, so a second press turned the stack into a row. `alt+d`
  is the tall master on the left with the rest stacked beside it, every
  time; `alt+shift+d` is the wide master on top.
- **dwm out of the box.** New workspaces start as master and stack
  (`h_master`), a new window opens in the visible workspace and becomes
  the master, with the old master at the top of the stack, as dwm's
  attach does. Two settings bring the old shapes back: `[layout]
  default = "h_tiles"` for i3's equal columns, `[workspaces] new_window
  = "own-workspace"` for a workspace per new window. `[layout] attach =
  "stack"` keeps the master and puts a new window atop the stack
  instead. `scripts/install.sh` moves a config whose lines still carry
  the template's own comment along with the defaults; a line you
  rewrote is a choice and stays.

- **Desks look after themselves.** The menu's Profiles section listed
  every desk as `Default · <monitors>`, so a week of docking showed
  twenty sets of monitors with no way to clear them from the menu. The
  menu now lists only the profiles you saved by name. A desk is filed
  when you leave it only if it has a file already or stood for a
  minute, so a lead plugged in a moment after the dock leaves nothing
  behind; a desk not seen for thirty days is forgotten. `tatami desk
  list` still shows what is on file.

### Fixed

- **tatami cannot wake an app you closed.** Raising a window that had
  closed a moment earlier activated its app, and a document app with no
  windows left answers an activation by opening a new one: TextEdit kept
  coming back as "Untitled 4" after every close. A window is checked
  before its app is activated for it, and one that is gone is forgotten
  instead. A hot swap relaunches nothing (below), and every launch the
  restore does is now in the log, so an app you did not start can be
  traced to what started it.
- **A hot swap no longer leaves half a screen empty.** The manifest the
  old daemon hands over can name a window that closed in the same
  moment, and the new daemon held that window's slot open for the
  restore timeout: a minute of half a screen beside the terminal. The
  manifest is milliseconds old, so an adopting daemon drops every
  placeholder at once and relaunches nothing.
- **No more ghosts after a quit and relaunch.** When an app quit and came
  straight back, the quit was not always reported, so its dead pid stayed
  in the app list and its old window stayed a tile: the new window tiled
  beside a ghost at half width, closing the ghost failed with AX error
  -25212, and only a restart cleared it. Tracked pids are now checked
  against the kernel on every rescan and on every app launch, and a
  window any call reports as no longer existing is forgotten on the
  spot. Reported from the work Mac.
- **A window whose unpark could not be checked no longer stays parked.**
  When the frame read during verification answered nothing (the app
  busy, the window on its way out) the transaction was dropped but the
  requested on-screen frame was left as the expectation. Every later
  layout compared against it, took the unpark as already asked for, and
  skipped the write, so the window sat parked off-screen until the
  daemon restarted. Nothing read means nothing expected; the next layout
  writes again. Found and fixed on the work Mac.
- **An old layout cannot re-float your windows.** Desks and profiles
  saved before 1.0 recorded windows floated on a launch-time answer, and
  switching docks restored such a desk with every window floating again.
  A window saved floating comes back as a tile unless it floats now, by
  a rule or your own `alt+t` in this session.
- **A new window is a tile. Always.** An app still launching answers
  Accessibility with errors, so its first window could say its size was
  not settable, or refuse the first frame write, and tatami took it at
  its word: the window floated for good, on top of the tiles, and no
  move key would touch it until a profile restore re-attached it. Three
  rules now hold. Every standard window is tiled unless one of your
  rules floats it; what an app says about its size is not a reason to
  float. A frame write that errors is retried half a second, two and
  five seconds later, with the window a tile throughout, its slot kept
  and the keys live. A size an app refuses is a minimum for thirty
  seconds, not for life, so a window that ignored writes while launching
  stops being stuck at its launch size. A focus landing on a hidden
  window, which shows that workspace, is logged with the app and window,
  so a workspace that "went away" can be traced.
- **A laptop carried to a new desk spreads out.** Plugging the work
  laptop into the home monitors for the first time took the two work
  monitors away and brought three new ones in one change, and every
  work workspace folded onto the leftmost remaining screen, the laptop's
  own: windows piled on top of each other there while the big monitors
  sat empty. Monitors that leave and monitors that arrive in the same
  change now pair up left to right, so the work layouts land on the new
  monitors; only what is left over folds onto the first screen.
- **A dock is one desk change, not four.** A dock lights its monitors
  one at a time, a second or so apart, and each half-connected set was
  taken as a desk of its own: the layout was filed and restored at every
  step, windows jumped through each intermediate arrangement, and a day
  of docking left a list of desks that never existed. A screen change is
  now acted on once the screens have been still for two seconds. The
  leftovers go with `tatami desk delete <id>`, which the CLI help now
  lists.
- **Undocking no longer makes windows refuse to resize.** Parking a
  window taller than the laptop screen had macOS cut it to fit, and
  tatami read that as the app refusing the frame: the cut height became
  the window's minimum, and on the laptop nothing would split or resize
  again until the daemon restarted. A parking write is accepted wherever
  it lands; only a visible frame can make a window stubborn.

## [1.0.0] - 2026-10-19

The first release: built and tuned on a four-monitor desk from
2026-10-10, a daily driver on two Macs since 2026-10-16. Install with
`./scripts/install.sh`; releases are tagged `v1.0.0` and so on, and
`scripts/install.sh --upgrade` moves a running daemon to a new build
without touching a window.

### Added

- **A version you can read.** Every build said `0.1.0`, so a Mac could
  not tell whether it had last week's daemon or today's. `tatami
  --version`, `tatami ping` and the daemon's log now say the release
  and the commit it was built from, `1.0.0 (db350f2)`, with a `+` after
  the hash when the tree had uncommitted changes. From here the number
  moves: patch for fixes, minor for features, major for anything that
  changes what a config or a saved layout means.
- **dwm's master and stack.** `layout master` (`alt+d`) turns the
  focused container into one big window with the rest stacked beside it,
  `h_master`, or on top of a row of them, `v_master`; `alt+d` again
  flips between the two and `alt+shift+e` goes back to tiles. The
  master takes `[layout] master_ratio` of the space (0.55) until `alt+←`
  `alt+→` move the split; `alt+↑` `alt+↓` trade height within the
  stack. The movement keys keep their meaning: `alt+shift+h` from the
  stack makes that window the master, as dwm's zoom does, `alt+shift+j`
  `alt+shift+k` reorder the stack, and `alt+h/j/k/l` cross the split by
  geometry. A new window still opens after the focused one. The split
  is saved with the layout; `balance-sizes` puts it back to the default.
  `[layout] default = "h_master"` makes every new workspace start that way.
- **A quieter overview.** The title line listed every key and the list
  repeated what it could show: a window count beside a monitor whose
  windows were listed under it, a `workspace 1` line under a monitor with
  nothing else. The title is `desk`, counts appear on collapsed monitors
  only, a workspace line only where a monitor has several, titles are
  cut shorter, and the keys are a list `?` adds under the outline and
  hides again.
- **The overview shows what you are pointing at.** Arrowing through the
  list told you a window's name and monitor and nothing else, so picking
  between two Chrome windows was a guess. Now a window row is outlined on
  the desk where the window stands, and resting on a window whose
  workspace is hidden switches its monitor to that workspace after a
  moment, and a window behind another (a floating one under a tile)
  comes to the front: a peek, with nothing focused. Close the overview
  without picking it and the monitor goes back to what it showed, the
  front window back in front. A header still outlines its monitor.
- **Close or move a window from the overview.** `q` closes the
  highlighted window (no window is lettered `q`; `⇧⌫` while searching).
  Hold shift to send it, the way a chord sends the focused one:
  `⇧←`/`⇧→` to the monitor beside, `⇧1`…`⇧9` to that workspace of its
  monitor (made if need be). The
  window is not followed: the list stays open with the highlight on it
  in its new place, so a desk can be sorted out from one sheet instead
  of a focus, a chord and another `alt+o` per window.
- **Named profiles, from the menu.** The menu bar item has a Profiles
  section: the Default entries are the desks (one layout per set of
  monitors, kept by itself, the present one checked), the named ones
  follow, picking any applies it, "Save profile…" asks for the name on
  the sheet (type, Enter), and "Delete profile" lists them. Checkpoints were the
  same thing without a way in from the menu or a name you could type;
  `tatami profile …` replaces `tatami checkpoint …` (still accepted) and
  the files move from `checkpoints/` to `profiles/` on first start.
- **A layout per desk.** A laptop docked to two monitors at work and
  three at home kept one layout: unplugging folded the missing monitor's
  workspaces into the rest, plugging back in did not undo it, and a
  restart on the other set of monitors mapped windows onto whatever was
  there. Each set of connected monitors is now a desk with its own
  layout file, written along with every save. Unplugging files the
  layout you were on and, if the desk you are now on was ever saved,
  applies that one to the windows present; plugging back in does the
  reverse. A desk switch launches nothing. The menu bar item lists the
  saved desks with the present one checked, picking one applies it, and
  `tatami desk list|save|restore|delete` does the same from a shell.
- **Start at login is a switch.** The installer turned it on with no
  way to turn it off short of `tatami service uninstall`, which also
  stops the daemon. "Start at login" in the menu bar item (checked when
  the launchd agent is installed) and `tatami service enable|disable`
  flip it without touching the running daemon; `tatami service
  start|stop` run it under launchd.
- **"Edit config…" always has a file to open.** The menu item ran
  `open -t` on `~/.config/tatami/config.toml` and, with no file there,
  TextEdit said so and nothing happened. `edit-config` (the menu,
  `tatami edit-config`) first writes the template when the file is
  missing, every option at its default with a comment, then opens it in
  TextEdit or in `editor` under `[general]` (`"code"`, `"zed"`).
  `tatami config-template` prints the same, and the installer seeds a
  missing config from it. `[general] start_at_login`, which did nothing,
  is gone.
- **The install checks the daemon came up.** After installing the agent
  the script waits for `tatami ping` and prints what it said (version,
  Accessibility, counts); without Accessibility it says so and opens the
  System Settings pane. `tatami ping` itself now answers in words
  (`pong: tatamid 0.1.0, Accessibility granted, 8 windows on 6
  workspaces`) instead of `pong`.
- **The sheet is a little see-through** (84% instead of 94%).
- **Upgrades hot-swap the daemon.** `scripts/install.sh --upgrade` used
  to quit the daemon (every hidden window came back on screen for a
  moment) and start the new build, which restored the layout. The daemon
  now starts the new `tatamid`, hands it the socket and the layout in a
  manifest, and exits once it is serving: no window moves and nothing
  for launchd to notice. (It briefly exec'd the new binary over itself
  instead, which turned out to cost the menu bar item: macOS never shows
  a status item to a process that exec'd itself, so after the first swap
  the icon was gone until a cold start.) `tatami hot-swap`, `alt+s u`, the menu bar item or
  `SIGUSR1` do it at any time; the installer falls back to the cold
  restart for a daemon from before this change, and once more the first
  time you install this one. A saved layout is now also restored without
  a first tiling pass, so a start no longer flashes the interim layout.
- **New windows get their own workspace.** A window opens on the lowest
  empty workspace of its monitor and fills it; the tenth tiles into the
  visible one. Tiling is a move into another window's workspace
  (`alt+shift+N`, `alt+m N`). `new_window = "tile"` under `[workspaces]`
  keeps i3's open-beside-the-focused-tile behaviour.
- **The laptop alone shows one app at a time.** Unplugging every
  monitor folded four monitors' worth of windows into the laptop's
  workspaces by name, so workspace 1 held every app that had been on a
  1, tiled nine-up on a 14-inch screen. Arriving on a desk never saved
  now gives every app a workspace of its own on its monitor, its windows
  tiled together there as macOS groups them, when `new_window = "own"`
  (the default); nine workspaces go a long way that way. `"tile"` keeps
  the fold. A desk saved before is restored as it was.
- **The overview outlines the monitor you are on.** Walking the `alt+o`
  list, the number and name of a header say which monitor it is, and on
  a desk of four that still meant counting. The monitor the highlight is
  on (a header, or the monitor of the highlighted window) now has a blue
  border on screen, the way Displays settings marks the display you
  pick; it follows the highlight and goes when the overview closes.
- **The overview searches your keys too.** Forgetting a chord meant
  `alt+/` and reading. In the overview's search (`alt+o` `/`), the text
  now also matches bindings by chord, command or mode, listed under
  `keys` as you would press them (`alt+s u  hot-swap`), and `Enter` on
  one runs it. Keys match on word starts, so `h` lists what the `h` key
  does and a stray letter inside a word stays quiet.
- **The overview is an outline.** Monitor tabs switched with `←`/`→`
  put the arrows at odds with each other; now `↑`/`↓` walk one list of
  monitor headers and windows, `→` expands the highlighted monitor, `←`
  collapses it (from a window too), and `Enter` focuses a window or
  toggles a header. The highlight starts on the window you're in, with
  that monitor expanded and the others folded; `1`-`9` expand monitor N.
  A search looks under every monitor, folded or not. The list is set
  without the `→` on every line, with a blank line between monitors and
  a fixed column for the highlight, and it may use half the screen.
- **A tiling window manager for macOS in the shape of AeroSpace**, using
  only the public Accessibility API: a daemon (`tatamid`) that owns every
  window on the main thread's run loop, and a thin CLI (`tatami`) over a
  Unix socket speaking length-prefixed JSON. Commands use AeroSpace's
  names, so its configs port.
- **Workspaces per monitor.** Each monitor has its own `1`…`9`; `alt+3`
  switches the monitor under the pointer, and two monitors can show a
  `2` at once. AeroSpace's shared pool is `model = "shared"`. Hidden
  workspaces park their windows one point inside their own monitor's
  edge, in a corner no neighbour touches; quitting, a signal, or the
  next start after a crash puts everything back.
- **plyterm-shaped keys with Alt.** One-press chords for the daily set,
  four group chords (`alt+w` workspaces, `alt+m` move, `alt+r` resize,
  `alt+s` service), sticky and one-shot modes, `[modes."*"]`, presets
  with `extends`, and the which-key sheet: hold Alt 300 ms and it lists
  the chords on the monitor under the pointer. `alt+n`/`alt+p` cycle the
  tiles; `alt+arrows` resize and `alt+shift+arrows` move, as in plyterm.
- **`flip` (`alt+e`)**, the one-key split: the focused tile and its
  neighbour become a stacked pair; again to undo, back at the row's
  usual share. `alt+shift+e` flips the whole container. `alt+v`/`alt+b`
  choose where the next window opens.
- **Layouts that survive a restart.** `state.json` is written a second
  after every change; on start, windows go back to their slots and
  missing apps are relaunched and slotted in as they appear. Named
  checkpoints: `tatami checkpoint save|restore|list|delete`.
- **A menu bar item** with each monitor's workspaces and the service
  actions, and a status flash naming why a chord did nothing.
- **`alt+o`, the desk overview and switcher:** the sheet, always on the
  main monitor, lists every monitor with its workspaces (visible one
  starred) and a lettered line per window. A letter, or `/` then typing
  with `↑`/`↓` and `Enter`, focuses that window wherever it is; lines
  and headers can be clicked too. Cmd-tab cannot reach an app macOS has
  lost track of (plyterm after a hot swap); this can. `Esc`, a chord, or
  `alt+o` again closes it. `focus --window-id <n>` and `overview <n>`
  are the commands behind the clicks. It opens on the main display by
  default; `overview_monitor` under `[general]` picks another (`pointer`,
  `focused`, a number, part of a name) for desks where the laptop lid
  makes the wrong display "main".
- **Mouse:** drag a tile onto another monitor to move it there, over
  another tile to swap, anywhere else to snap back.
- **Minimum sizes belong to the layout.** A window that refuses a width
  keeps it and the other tiles pay; when the minimums alone exceed the
  monitor the tiles overlap evenly rather than leaving the screen.
  Fixed-size windows and System Settings, Calculator, Archive Utility,
  Installer and Digital Color Meter float by built-in rules; a user's
  `[[rules]]` are checked first.
- **Installer** in plyterm's shape: `scripts/install.sh` builds, installs
  to `~/.local/bin`, signs with a one-time `tatami-codesign` identity so
  the Accessibility grant survives upgrades, seeds the config, installs
  the launchd agent, and on `--upgrade` restarts a changed daemon cleanly.

### Fixed

- **A floating window moved to another monitor now belongs there.** It
  kept the workspace it was floated in, so a terminal floated on the left
  monitor and put on the centre one was hidden by `alt+2` on the left and
  brought back by `alt+1` fitted into the left monitor, while the app's
  own window placement pulled it to the centre again. A float that comes
  to rest with its centre on another monitor joins the workspace showing
  there, where it stands; the window itself is not moved.
- **Two identical monitors are two monitors.** macOS derives a display's
  uuid from its EDID, and identical panels without a serial share one.
  Matched by uuid, the pair was a single monitor to the daemon: the one
  listed last won the frame, so `alt+2` then `alt+1` on the left one laid
  its windows out on the right. A shared uuid now gets `#2`, `#3`…
  appended left to right, the same way on every connection, so saved
  desks still match. Every screen change also logs the monitors it sees
  (`screens: 1 <name> <geometry> <uuid>; …`), the one record of a desk
  elsewhere when a report comes in.
- **Focusing a window from the overview no longer flips workspaces on
  other monitors.** Raising a window activates its app, and macOS
  reports the app's previous key window as focused first. When that
  window was parked on a hidden workspace of another monitor (Chrome
  with a window per monitor), the daemon took the report as a Cmd-tab
  onto it and switched that workspace in, so an `alt+o` pick could
  change what two monitors showed and leave the wrong window focused.
  A focus report for a parked window of the app we just raised, within
  a second, is now ignored and the asked-for window raised again; a
  real Cmd-tab or Dock click a moment later still switches.
- **A workspace picked from the menu switches the monitor it is listed
  under.** The rows sit under their monitor's header but sent a bare
  `workspace N`, which acts on the focused monitor, and clicking the menu
  bar never changes that; so picking "2" under the second monitor could
  switch the first one instead, and two monitors ended up showing the
  same workspace. Each row now names its monitor (`focus-monitor N ;
  workspace W`), focus goes there, and the other monitors keep theirs.
- **Granting Accessibility slots the windows back.** A daemon that
  started without the grant kept the saved layout waiting, but when trust
  arrived it rescanned the screen and treated every window it found as
  new, opening a workspace per window; the saved slots then timed out a
  minute later. A window found by a rescan now takes its saved slot like
  one that just opened.
- **A start without Accessibility keeps the saved layout.** A daemon
  that starts untrusted sees no window, and the restore session gave up
  after a minute and the next save wrote the empty desk over the real
  one. The session now waits for trust and gets its full timeout from
  then, and nothing is saved while untrusted.
- **`tatami quit` quits.** launchd's `KeepAlive` brought the daemon
  straight back (every quit in the log was followed by a restore two
  hundred milliseconds later). The agent now restarts a crash only;
  `tatami service start` or the next login brings it back.
- **Going to another monitor by keyboard sticks.** `alt+w n` and
  `alt+h/l` across an edge moved focus, but the next chord snapped back
  to the monitor under the pointer. The pointer now follows keyboard
  focus across monitors (`[general] mouse_follows_focus`, default on).
- **A config written after the daemon started is hot-reloaded.** The
  watcher gave up when `~/.config/tatami/` did not exist yet; it now
  creates the directory and watches it from the start.
- **`tatami subscribe --all` works.** The daemon checked the raw topic
  list and refused `--all`; it now expands to every topic.
- **Saving a checkpoint from `alt+s c` or the menu works.** Only the CLI
  path reached the daemon's checkpoint code; keys and the menu now hand
  the request over.
- **A floating window left parked by a killed daemon comes back.** Tiled
  strays always did, through the layout; floating ones were adopted where
  they were, one point inside a corner, and stayed there.
- **A resize always wins over a neighbour's minimum.** Growing a pair
  beside Bruno and Claude stopped once those two reached their minimum
  widths. The weighted share is now a floor for every tile: a neighbour
  that cannot shrink keeps its minimum and is overlapped instead, the
  focused tile is raised on top, and the row still ends at the screen
  edge.
- **Resizing works in a crowded row.** When a row's minimum widths
  already exceed the monitor (four Electron-style apps on a 1920 px
  display), every tile was pinned to exactly its minimum and resize did
  nothing. A tile now gets the larger of its minimum and its weighted
  share, so growing it makes it wider and it overlaps its neighbours
  more; everything stays on screen.
- **Resizing no longer tops out.** Growing a tile took equally from its
  siblings and stopped once the smallest would fall below a tenth of the
  row, so a tile in a row of four could never pass about 70%. The share
  floor is now a sliver; the real floor is each window's own minimum
  size, which the layout enforces.

### Known limitations

- The key table is the ANSI US layout; other layouts map by position.
- Resizing a tile by dragging its edge snaps back (resize with the keys).
- macOS's own fullscreen (the green button) takes a window out of
  tatami's hands until it leaves that mode.
- Hot-plugging a monitor is handled but has not been exercised much.
- No `.app` bundle: the Dock never shows tatami; the menu bar item is
  the way in.
