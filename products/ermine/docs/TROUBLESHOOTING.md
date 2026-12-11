# Troubleshooting

## Where to look first

| Where | What |
|---|---|
| `ermine://log` | the recent log; `?level=error` or `?level=warn` filters it, `:messages` opens it at `info`, `ermine://plainlog` is plain text |
| `~/.ermine/ermine.log` | the log of a run started from a terminal, or from a launcher that throws output away (Pluck, a key binding; Linux): the last hour, errors and panics the last day (since 2.0.0). Every start writes its first line, its startup milestones and the window's keyboard decisions there even without `RUST_LOG` |
| `RUST_LOG=ermine=debug ermine -f` | run in the foreground with key, mode and command tracing on the terminal; `ermine=trace` adds raw key events |
| `~/.ermine/cache/cef/cef.log` | Chromium's own warnings and errors, kept as long |
| `ermine --check-config` | problems in `config.toml` and `autoconfig.toml` |
| `ermine://version` | versions, the home directory and the profile in use |

## Config problems

A warning at startup means a setting or binding was skipped; the rest of the file still
applied. `ermine --check-config` lists every problem without starting the browser and
says what to write instead of a name 1.0.0 removed. A file that is not valid TOML is not
applied at all: the check prints the line. `:config-diff` shows what is in effect beyond
the defaults.

## A key does nothing

- `:keys` (or `<Space>?`) lists what is bound; `:bind KEY` shows one binding.
- Start with `RUST_LOG=ermine=debug ermine -f` and press the key: the log shows the key
  as Ermine read it and `definitive match for ...` when a binding fired.
- In insert mode most keys go to the page; press `<Escape>` first.
- On macOS a shifted symbol with ⌘ is the symbol: write `<Meta-?>`, not `<Meta-Shift-/>`.
  For letters write the Shift: `<Meta-Shift-p>` (`<Meta-P>` is ⌘p).

## Slow start or "waiting for the previous instance"

Chromium locks its profile (`~/.ermine/cache/`). Right after a quit or `:restart` the old
process may still hold it, and Ermine waits up to 8 seconds for it. Do not kill Ermine and
start it again at once; quit with `:quit` and give it a moment. A second `ermine` on the
same home directory does not start a second browser: it hands its URLs to the running one.
`ERMINE_NEW_INSTANCE=1` with another `ERMINE_DIR` runs a separate one.

## macOS: the wrong Ermine starts

`open -a Ermine`, Spotlight and the Dock ask Launch Services, which may pick an
`Ermine.app` left in a source tree (`bundle/Ermine.app`, same bundle id) over
`/Applications`. The installer re-registers the installed copy; to do it by hand:

```sh
/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister -f /Applications/Ermine.app
```

`ermine` from `~/.local/bin` always runs the installed copy. `ermine --version` tells you
which version you got.

## macOS: permissions asked again after an upgrade

The bundle was installed unsigned (`ERMINE_SKIP_CODESIGN=1`, or the signing identity could
not be created over SSH). Run `./scripts/install.sh --upgrade` from a GUI session; see
[INSTALL.md](INSTALL.md#code-signing-on-macos).

## Linux: the window stays black or does not open

Ermine's tab bar and statusbar draw through Vulkan or OpenGL. Without a GPU driver, Mesa's
software renderers work:

| Path | Package | Notes |
|---|---|---|
| Vulkan, lavapipe | Arch `vulkan-swrast`, Ubuntu `mesa-vulkan-drivers` | preferred when installed |
| OpenGL, llvmpipe | `mesa` | used when Vulkan is missing; `VK_DRIVER_FILES=/nonexistent ermine` forces it |

`adapter: NotFound` in the log means neither worked. Ermine runs on X11; on Wayland it
needs XWayland (`DISPLAY` set). Pages that crash at once on Ubuntu 24.04 point to the
sandbox: see [INSTALL.md](INSTALL.md#debian-and-ubuntu-untested).

## Linux: Ermine started but nothing shows, and typing does nothing

Under dwm a new window is tiled and given the keyboard, but a fullscreen window (a
terminal in fullscreen) stays above it: the new window is invisible and takes every key,
so the screen looks frozen. When Ermine's window opens (or `ermine URL` raises it) under a
fullscreen window, Ermine asks the window manager once to take that window out of
fullscreen, so both are tiled (`window: opened under the fullscreen window` in
`ermine.log`). If it is still covered a second later (a window manager that ignores the
request), or the cover is not fullscreen, Ermine leaves the keyboard with the window in
front (`window: under another window`) until it is uncovered. Pluck does the same for
every app it starts. Programs started some other way behave as dwm makes them.

A start that has not got Chromium up, the first page created and the window drawn within
40 seconds ends by itself (exit status 3) and logs what it was waiting for
(`startup: not done after 40 s`); `ERMINE_STARTUP_TIMEOUT=SECONDS` changes the bound, `0`
turns it off.

## Sign-in prompts and corporate SSO

HTTP and proxy sign-ins ask in the statusbar (and answer from `~/.netrc` first). Kerberos,
client certificates, staying signed in across restarts and Entra ID device sign-in are in
[SSO.md](SSO.md); `ermine://sso` shows what the macOS SSO extension answered.

## I have to sign in again

Nothing needs configuring to stay signed in. Google (Gmail, Drive, YouTube), GitHub and
most sites keep a sign-in in *persistent* cookies, which Ermine keeps across quits,
restarts, upgrades, crashes, days of uptime and closed tabs, until the site lets them
expire. Cookies reach the disk within about 5 seconds of being set, so even a killed
Ermine keeps a sign-in it finished. *Session* cookies (no expiry) are treated as Chrome
treats them: they come back when your tabs come back (after a crash, `:restart`, an
upgrade, or at every start with `auto_save.session = true`) and are deleted at any other
start. `auth.cookies.persist_session` keeps them for the sites you list, whatever the start
([SSO.md](SSO.md#staying-signed-in)).

If a site still signs you out after a restart:

- `content.retention.forget_after` set? Then every site not on `content.retention.keep` is
  forgotten that many minutes after its last tab closed; `ermine://retention` lists what
  went. Add the site (`"google.com"`, `"youtube.com"`) to the keep list, or remove the
  setting. Without `forget_after` (the default) the keep list does nothing.
- macOS asked for Ermine's Keychain item `dev.dhishumb.ermine` / `cookies` and you chose
  Deny, or the item changed: Chromium cannot decrypt the cookies it saved and drops all of
  them, and every site signs you out once. Choose Always Allow; `ermine store unlock`
  asks again.
- A private tab keeps nothing, by design.
- A sign-in that runs inside another site's frame (Teams, Outlook on the web) needs that
  site's third-party cookies: `content.cookies.accept = "all"` for it with a `[[pattern]]`
  ([CONFIG.md](CONFIG.md#third-party-cookies)). Google's own sign-in is not one of these: it
  moves between `accounts.google.com`, `mail.google.com` and `youtube.com` as top-level
  pages, whose cookies are first-party.
- The site's own policy: a Google Workspace or company account may require signing in
  again after a set time, in every browser.

To check in two minutes: sign in, `:quit`, start Ermine again and open the site. Every
start and quit writes one line to `ermine.log` about the session cookies
(`cookies: session cookies at start restored=true decision=Keep`, `... at quit ...`).

## Bookmarks did not load

If `~/.ermine/bookmarks.toml` cannot be read (a typo after a hand edit), Ermine says why,
shows the reason on `ermine://bookmarks` and never writes the file while it is broken, so
nothing is lost. Fix the file and run `:bookmarks-reload`.

## The editor does not open

The statusbar says why (`no editor found`, `nvim not found`). Set `editor.command`, for
example `["zed", "--wait", "{file}"]`; the command must wait until you close the file. See
[GUIDE.md](GUIDE.md#editing-in-your-editor).

## Ads are not blocked

Run `:adblock-update` once; the lists are downloaded, not shipped. Check
`content.blocking.enabled` and that the site is not in `content.blocking.whitelist`.

## The installer refuses

"Ermine is running from ...": quit it (`:quit`) and run the installer again. Chromium
starts helper processes from the bundle, and a half-replaced bundle breaks the running
browser. `ERMINE_FORCE=1` replaces it anyway.

## Pages stop loading, or "The page engine is not responding"

Ermine's tab bar and commands are its own, and pages are Chromium's; Chromium runs only
when Ermine pumps it. Since 3.13 a watch keeps it pumped and checks it: if pages stop
loading while the tab bar still answers, the statusbar says "The page engine has not
answered for ...; trying to wake it", and, if that does not help within 20 seconds, "The
page engine is not responding. :restart reopens Ermine with your tabs". `:restart` works
then too: the old process ends (at most about 25 seconds) and the new one opens the same
tabs. `ermine-cli eval` and the other page reads give up after 20 seconds with an error
that says so, instead of waiting for ever. Every such finding is an `ERROR` line in the
log (`ermine://log?level=error`, or `~/.ermine/ermine.log`), kept a day, starting with
`pump watch:` (what was waiting, the last pump, the counters) or `main thread:` (Ermine's
own loop did not come back for 15 seconds). Please keep those lines when you report it.

A single page that stops answering (a script in a loop) is Chromium's "page
unresponsive": the statusbar asks "Tab N is not responding (title). End it and reload the
page?"; `y` ends that page's process and reloads it, `n` or `<Escape>` waits (Chromium asks
again if it stays stuck). A page that fails to load at all is logged as an `ERROR` line
too (`load failed in tab N: ...`, the address without its query).

## Crashes

A page whose renderer crashes is reloaded, with a message in the statusbar. If Ermine
itself ends without quitting (killed, crashed, the machine went down), the next start
opens the tabs it had (since 3.13; the statusbar says so): Ermine keeps them, every few
seconds while they change, in an internal session that a clean quit deletes. If Ermine
itself crashes, the reasons are in `~/.ermine/ermine.log` (or the terminal with `-f`) and
`~/.ermine/cache/cef/cef.log`; the system keeps a crash report too: on macOS in
`~/Library/Logs/DiagnosticReports/` (files starting with `ermine`), on Linux with systemd
in `coredumpctl list ermine`.
