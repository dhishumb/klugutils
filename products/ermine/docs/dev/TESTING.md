# Testing

Ermine has no CI gate. The repository is private and spends no GitHub Actions minutes,
like its siblings plyterm and kludge; `.github/workflows/ci.yml` exists but nothing relies
on it. The gates are the ones you run yourself:

```sh
cargo fmt --check
cargo clippy -p ermine-core -p ermine-rpc -p ermine-cli -p xtask --all-targets -- -D warnings
cargo test -p ermine-core                    # the ported qutebrowser suites
cargo test -p ermine-app -p ermine-rpc       # the app's and the protocol's unit tests
python3 -I tools/check-interfaces.py         # docs/INTERFACES.md + docs/RPC.md vs the code
```

`cargo clippy --workspace --all-targets -- -D warnings` is the goal, but at 1.0.0 newer
clippy releases (1.98) report lints in `ermine-app` (`type_complexity`,
`collapsible_if`, ...) and in `examples/rust` that predate them; until those are cleaned
up, run it without `-D warnings` and add no new warnings in the files you touch.

On a Linux box (the maintainer uses `megabox`), run the smoke test twice, once per
renderer path:

```sh
cargo xtask bundle && tests/smoke.sh
VK_DRIVER_FILES=/nonexistent tests/smoke.sh
```

## Unit tests

**`ermine-core`** carries the tests of the qutebrowser modules it ports (`keys`,
`keyparser`, `modeman`, `split`, `command`, `config`, `hints`, `completion`, `urlmarks`,
...) next to tests for Ermine's own modules (`panes`, `keyhint`, `editor`, `check`,
`removed`). They need no browser, no display and no CEF; this is the suite to run after
every change to the core. Some tests guard project rules rather than behaviour:

- `commands::tests::registry_has_every_command_the_defaults_use` parses every default
  binding (both platforms) against the command registry;
- `commands::tests::descriptions_say_ermine` fails when a command or setting description
  says "qutebrowser" where it means the running browser (`QUTEBROWSER_ALLOWED` lists the
  exceptions and fails when one is no longer needed);
- `defaults::tests` pins the pane chords per mode and platform.

`ermine-core`'s `tests/serp_js.rs` runs the search results extractor
(`crates/ermine-app/src/js/serp.js`, RPC `search.results`) on the fixtures in
`tools/testpages/serp/` under Node (`node tools/testpages/serp/run.js FIXTURE [--expand]
[--ready=loading]` prints its raw answer) and reads the answer with
`ermine_core::serp::read`. The repository has no JavaScript engine of its own: without
`node` on PATH these tests say SKIP and pass. `google-2026-12.html` is a sanitised copy of
a real Google results page (December 2026, with a collapsed AI Overview; the 3.9.0
extractor, written against hand-made markup, read none of it), and its `-no-overview` and
`-no-results` variants are cut from it; each file's comment says what was kept, removed
and changed by hand. The small fixtures (consent, CAPTCHA, sign-in, blank, loading, a
pending overview) are hand-written. Since 3.11.0 the answer blocks (`answers`) are tested
on sanitised copies of real pages saved from a never-signed-in scratch profile
(6 December 2026): `-sports` (a schedule's match cards), `-weather`, `-currency`,
`-clock`, `-standings` (a league table and the side panel's stat tabs), `-panel` (a
knowledge panel: description, facts, hours) and `-population` (no box); their comments
say what was kept.

When Google changes its page again, save the live DOM of a results page from a test
profile: a debug build started with `ERMINE_TEST_SERP_DUMP=<dir>` (and a scratch
`ERMINE_DIR`, `ERMINE_TEST_MOCK_KEYCHAIN=1`, `--hidden`: no window) writes each reading
of the hidden page to `<dir>/serp-<id>.html`, or use `ermine-cli html` on a tab showing
it. Run `run.js` on it outside the
repository (it parses a 2 MB page in under a second), fix the extractor, and add a new
reduced copy only after taking out everything personal: the account, scripts and inline
JSON, `ved`/`ei`/session parameters and token-bearing ids, images, and the prose. A saved
page of a signed-in profile names the account; it never goes into the repository as it
is. To drive the real hidden page without Google, load a fixture over `serve.py` and call
`ermine-cli call search.results '{"url": "http://127.0.0.1:8790/serp/google-2026-12.html"}'`
(its relative `/goto` links then point at the local server, so the answer's links do too).

`ermine-core`'s `tests/linknav_js.rs` runs link navigation's page script
(`crates/ermine-app/src/js/linknav.js` on top of `hints.js`) under Node in a small fake DOM
(`tools/testpages/linknav/run.js`, one scenario per test: order, skipped elements, where
the first step starts, the ends, a focused text field, removal, what a follow answers, the
highlight box, the list cache, hints' own `find`). `node tools/testpages/linknav/run.js
[SCENARIO]` runs them directly. The fake DOM gives boxes instead of laying out, so it pins
the logic, not how the box looks on a real page. Without `node` on PATH these tests say
SKIP and pass.

**`ermine-app`** has unit tests for the pure parts of the browser: netrc parsing and
certificate rules (`auth.rs`), sessions, greasemonkey headers, process helpers, block
lists, hint helpers, page rendering helpers, RPC subscriptions, and the startup handling
of removed config names (`shell.rs`). They compile against CEF but do not start it, so
they run without a bundle. `ermine-rpc` tests the socket rule and framing; `xtask` tests
the key-name mapping of `cargo xtask keys`.

## The smoke test: `tests/smoke.sh`

A headless end-to-end test of a Linux bundle. It starts its own Xvfb and a fresh
`ERMINE_DIR`, launches `bundle/ermine`, and drives it entirely over RPC with
`bundle/ermine-cli` and the Python SDK: no key events, so no window manager. It prints
`PASS`/`FAIL` per check, exits non-zero on any failure and then prints the last 80 lines
of Ermine's log.

What it checks, in order:

- `ermine --check-config`: a `config.toml` with every kind of removed name exits 1 and
  lists them; an empty home directory exits 0.
- Startup: the RPC socket answers, `version` reports this version, a full Chromium
  version and protocol 1; the first tab opens.
- The bundled `ermine-extras` runs only while it is used: `<Space>o` is bound to `:jump`
  and no process runs before the first use; the first `:jump t1` starts it and focuses
  the tab; it exits after `ERMINE_EXTRAS_IDLE_SECS` (6 here) and the next `:jump` starts
  it again.
- Tabs and pages: `:open -t`, `eval document.title`, `ermine://version`.
- The startup line reads `sandbox: on (...)`, `site isolation: on (...)` (`hardening.rs`
  looks at the renderers: a nested PID namespace and seccomp-bpf on Linux).
- Panes, by the focused pane's `innerWidth`: `:pane-new`, `:pane-focus left`, `:pane-zoom`
  twice, `:pane-break`, `:pane-move 2`, `:tab-merge 2`, `:pane-close`, the last pane
  closing its tab, a removed `:tile-focus` refused.
- Panes over RPC with an event subscriber (Python SDK): `tab.current`, `pane.open` with
  its `pane.opened` event, `pane.move` to a new tab and back (`tab.opened`, `tab.closed`),
  `pane.focus`, a pane id refused as a tab id (`-32003`), `pane.layout`, the
  `ermine://tabs` pane links, `:tab-select 1.3`, `pane.close`.
- `:bind <Alt-h>` shows the default pane chord.
- Removed names: the rest of `config.toml` applies, the old values go nowhere, each name
  warns at startup, `:set` and `config.get` refuse them.
- Hints on `tools/testpages`: 8 labels in shadow DOM, 4 on a portal menu (and following
  one clicks it), 6 in a modal `<dialog>` with the labels in the top layer, `scroll-page`
  on a scroll-locked page.
- `devices.html`: WebUSB, WebHID, Web Serial and Web Bluetooth are absent or refused at
  once, MIDI sysex is denied without a prompt; `frames.html`: a web page cannot frame
  `ermine://bookmarks` or navigate to `qute://version`.
- Paste into the command line (xdotool and xclip): `:open ` then Ctrl+V or Ctrl+Shift+V
  pastes the clipboard, Shift+Insert the primary selection; a paste with line breaks
  runs nothing until Return, and a URL broken over two lines comes back whole;
  `<Ctrl-C>` stays `completion-item-yank`.
- A loopback sign-in (`tools/testserver/loopback.py`, the shape of `claude /login`): a
  second `ermine URL` hands the consent page over, a form post answered with a 302 and a
  script's `location.href` each send the tab to `http://localhost:PORT/callback`; the
  listener gets `code` and `state` byte for byte and the tab goes on to the success page.
- The tab bar: `tabs.show never` gives the page 26 px, `tabs.position bottom`, a vertical
  tab bar refused.
- Windows: `:open -w`, `:close` closes one window and Ermine keeps running.
- `:quit` exits 0, and the log has no panic.
- At the end, `tests/install-sweep.sh` (also runs alone, on macOS too, needs `cc`): with
  fake processes in a scratch install, `install.sh --upgrade` stops the orphaned helpers
  of the bundle it replaces (one ignores SIGTERM) and leaves a browser, its helper and
  another bundle's orphan alone.

### Running it

On Linux, from the repository root:

```sh
cargo xtask bundle
tests/smoke.sh                               # bundle/ by default
tests/smoke.sh /path/to/bundle               # another bundle directory
SMOKE_DISPLAY=:98 tests/smoke.sh             # when :99 is taken (megabox)
VK_DRIVER_FILES=/nonexistent tests/smoke.sh  # the GL (llvmpipe) path
RUST_LOG=ermine=debug tests/smoke.sh         # more log on failure (default ermine=info)
SMOKE_PLY_BIN=DIR tests/smoke.sh             # DIR holds ply and plyd: :config-edit in a Ply
                                             # tab too, in a Ply of the run's own (own HOME)
```

It needs `Xvfb`, `python3`, `curl` and coreutils' `timeout`; the key checks need
`xdotool`, the paste checks `xclip`. The chrome presents through
lavapipe when Mesa's software Vulkan is installed, else through llvmpipe on EGL's X11
platform; run it both ways, since the two paths fail differently
([BUILDING.md](BUILDING.md#linux)). It refuses to start when the display is in use, so
two runs on one machine need different `SMOKE_DISPLAY`s.

To run it from a Mac on `megabox` (no rsync there):

```sh
tar --exclude ./target --exclude ./bundle -cf - . | ssh megabox 'mkdir -p ~/ermine && tar xf - -C ~/ermine'
ssh megabox 'cd ~/ermine && cargo xtask bundle && SMOKE_DISPLAY=:98 tests/smoke.sh'
```

## The stall test and the soak: `tests/stall.py`, `tests/soak.py`

Since 3.13 (the pump watch, `docs/dev/ARCHITECTURE.md` "Pump scheduling"). Both start the
debug bundle with a scratch `ERMINE_DIR` under `target/`, a scratch store key
(`ERMINE_TEST_KEY`), Chromium's mock keychain (`ERMINE_TEST_BACKGROUND=1`) and no window
on screen (`ERMINE_TEST_INVISIBLE=1`: windows are created and never shown, and RPC does
not raise them), against `tools/testpages/serve.py` on 127.0.0.1, drive it with the
bundled `ermine-cli`, end it with `:quit`, and fail if any process of the scratch
directory is left (`pgrep -f DIR`).

```sh
cargo xtask bundle
python3 -I tests/stall.py            # inject control crash restart misc; about 2 minutes
python3 -I tests/soak.py --minutes 15 --tabs 8 --every 45
```

`stall.py` cases: `inject` drops every pump request CEF makes from 2 s after Chromium is
ready (`ERMINE_TEST_DROP_CEF_WORK=2000`, debug builds), as a lost request would, and needs
a page opened then to load within 10 s, `eval` to answer, and the watch's kept `ERROR`
line ("Chromium had work waiting ... and asked for no pump") in the log. `control` is the
same fault with `ERMINE_TEST_NO_RESCUE=1` (the watch probes and reports but neither
pumps nor rescues): the page must not load, `eval` must fail with the timeout error in
bounded time, and the log must say the engine is not answering; it shows that `inject`
passes because of the watch. `crash` kills a run with two named tabs (SIGKILL) after the
crash-recovery session was written and needs the next start to restore both tabs and
their names, then the name lookups (`tab.focus` `name`, `:tab-select name:`, `ermine-cli
focus name:`), and after a clean quit a start that restores nothing. `restart` is
`:restart` during the control's stall: the old process must end and a new one come up
with the tabs. `misc`: `window-top-toggle` and `tabs.show`, `window.hide_decoration` at
runtime, a failed load's log line. `soak.py` keeps `--tabs` idle tabs and every `--every`
seconds opens a page that must load within 10 s and answer `eval` within 20 s, then
prints the watch's log lines and the main process's CPU time.

## Sign-in cookies: `tests/cookies.py`

The same harness (debug bundle, scratch `ERMINE_DIR`, mock keychain, no window), with its
own threaded HTTP server for three hosts Chromium resolves to loopback and treats as
secure: `mail.site.localhost` sets the shapes a sign-in leaves (persistent host-only,
persistent `Domain=site.localhost`, session, `__Secure-`, `__Host-`, a secure session
one), `drive.site.localhost` is another host of that site, and `127.0.0.1` is another
site, reached by a top-level redirect hop (its cookies are first-party) and in a frame
(its `SameSite=None` cookie is third-party and refused by default). `/echo` answers with
the names of the cookies the browser sent, which is what the checks read; the kill case
also reads the cookie database the killed run left (names and flags). Every case signs in
on a profile that has had one run before.

```sh
cargo xtask bundle
python3 -I tests/cookies.py                    # restart restore pattern upgrade restart-cmd kill retention; about 4 minutes
python3 -I tests/cookies.py kill-slow          # SIGKILL 40 s after the sign-in
```

`restart` (a clean quit, a start that restores nothing: persistent cookies back, session
cookies gone), `restore` (`auto_save.session`: session cookies back with the tabs),
`pattern` (`auth.cookies.persist_session`: one site's session cookies kept regardless),
`upgrade` (install.sh's `_upgrade` save, quit and load), `restart-cmd` (`:restart`), `kill`
(SIGKILL 8 s after the sign-in: everything on disk, and the restored tabs get their
session cookies), `retention` (by default a closed site keeps its cookies past the window;
`content.retention.forget_after` set still forgets them; `ERMINE_TEST_RETENTION_SECONDS`).
3.13.0 failed `restore`, `upgrade`, `restart-cmd` and `kill` (nothing on disk 8 s after
the sign-in; Chromium commits 30 s after the first change, which `kill-slow` shows).

## The title bar: `tests/window_top.py`

macOS only, the same harness (no window on screen unless `--visible`; AppKit keeps a
window's style and frames all the same). It reads two things: the window's own state,
which Ermine reads back after every title bar change and logs (`window: title bar
hidden: style mask 0x800f, frame WxH, content view WxH, ...`), and the page's
`innerHeight`.

```sh
cargo xtask bundle
python3 -I tests/window_top.py                 # toggle fullscreen setting start; about 40 s
python3 -I tests/window_top.py --visible toggle
```

`toggle` (`xx` three times: hidden with the content view over the whole frame and the
page taller by the bar and the tab bar, shown again with the page as it was, the frame
never moving), `fullscreen` (`:fullscreen` first, which a test instance never really
enters, then `xx`), `setting` (`window.hide_decoration` set and unset on the open window),
`start` (`window.hide_decoration = true` in config.toml: the first window starts without
its bar). 3.14.0 failed `fullscreen` the way it was reported: the page grew by the tab
bar's 26 pt only.

## The downloads bar: `tests/downloads_bar.py`

The same harness (debug bundle, scratch `ERMINE_DIR`, mock keychain, no window, never
the active app, so every case runs unfocused), with a threaded HTTP server of its own on
127.0.0.1 (a port per run) that serves attachments fast, slowly, cut off part way, or
with byte ranges so Chromium resumes them. It reads the page's `innerHeight` and the
log's `downloads bar: N rows, H px, K hidden running` lines (written when the bar's room
or the statusbar's count changes), whose timestamps say when the bar went without asking
Ermine anything meanwhile: an RPC request wakes the event loop and would hide a timer
that never fires by itself.

```sh
cargo xtask bundle
python3 -I tests/downloads_bar.py              # every case; about 4 minutes
python3 -I tests/downloads_bar.py one dismiss  # some cases
python3 -I tests/downloads_bar.py --probe --bundle OLD.app   # timelines of an older build
```

Cases: `one`, `several`, `failed`, `canceled`, `tab` (finishing while another tab
shows), `long`, `resume`, `askcancel` (the location prompt dismissed) for the rows
leaving by themselves; `dismiss`, `esc`, `failure`, `new`, `toggle` for
`download-bar-toggle` (the download goes on to a whole file, the statusbar counts it, a
failure or a new download brings the bar back); `prompt` (open when done: the row leaves
at the finish). 3.16.0 passed the first group and failed every case of the second.

## Fuzzing

`fuzz/` holds cargo-fuzz (libFuzzer) targets for the parsers that read what a user may
get from elsewhere or what a local client sends. It is its own Cargo workspace, so the
root's `cargo build`/`test`/`clippy` never build it, and no shipped crate depends on it.
It needs a nightly toolchain and cargo-fuzz:

```sh
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz
fuzz/run.sh                  # every target for 10 minutes, one after another
fuzz/run.sh 60 markdown rpc  # some targets, 60 s each
cargo +nightly fuzz list     # (in fuzz/) the targets
```

| Target | What it reads | Checked beyond "no panic" |
|---|---|---|
| `keys` | key strings (`<Ctrl-x>ab`), raw key events | print and parse again give the same sequence (three ambiguities kept from qutebrowser aside: bare `<`/`>`, `<Shift-1>`, a modifier key with its own modifier) |
| `cmdline` | command lines: `split`, `;;`, aliases, arguments, `{url}`, completion | |
| `config` | config.toml with `[[pattern]]`, `--check-config`, bindings into the mode manager | autoconfig.toml reads back without warnings, writes the same |
| `urlmatch` | URL patterns and matching | a pattern prints as text that parses to it |
| `bookmarks` | bookmarks.toml, quickmarks, the folder operations | what is written reads back the same; every bookmark's folder exists |
| `importers` | Chrome JSON, Netscape HTML, qutebrowser `bookmarks/urls` | the import writes a bookmarks.toml that reads back the same |
| `markdown` | the help-page renderer, `is_script_url` | only the renderer's tags and attributes; no `<script`; every `href` http(s), mailto, `ermine://` or relative, as a browser decodes it |
| `urlclean` | a URL and a `content.tracking_params` list | a stripped URL is shorter, keeps its scheme and fragment, and a second pass strips nothing |
| `json_view` | the JSON viewer (`viewer::json_html`, `classify`), fed whatever a site serves as JSON | renders exactly what serde_json parses; only the viewer's tags and attributes; no `<script`; every `href` http(s) |
| `rpc` | `ermine_rpc::Message::parse`, every line on the socket | a message written back is one line that parses again |
| `session` | session TOML (`crates/ermine-app/src/session.rs`, compiled in as a module; no CEF), restored into the core pane model | written sessions read back and write the same |

`run.sh` runs with debug assertions (overflow checks), AddressSanitizer, a 1 s limit per
input and 2 GB of memory: a crash, hang or OOM stops the target and leaves the input in
`fuzz/artifacts/<target>/`. Reproduce it with `cargo +nightly fuzz run -a <target>
fuzz/artifacts/<target>/<file>`; fix it with a regression test in the crate's own tests
(not only a corpus file) and keep the minimised input as `fuzz/corpus/<target>/seed-<name>`.

libFuzzer keeps inputs to a few KB, too small to see stack depth or quadratic time. Also
run a built target once on large crafted inputs (100,000 `> ` or `[`, 50,000 nested or
unique folders, 20,000 bindings): `fuzz/target/<triple>/release/<target> -timeout=10 FILE`.
The first fuzzing pass found its markdown, import and binding fixes that way.

The corpus is `fuzz/corpus/<target>/`: a few `seed-*` files from the tests and docs,
which are committed, plus whatever libFuzzer adds while it runs, which `fuzz/.gitignore`
keeps out of git (delete it with `git clean -fdX fuzz/` along with `fuzz/target/`, about
700 MB). Run every target for 10 minutes before a release that touches one of these
parsers, and in each security pass; it is not a gate otherwise.
`crates/ermine-core/tests/hostile_input.rs` is the cheap stable-toolchain stand-in that
runs with the normal tests.

## Driving the real app

Prefer scripted sessions and RPC over synthetic keys: they run the same on both
platforms, they do not depend on which window is in front, and they are exact about time.

### ermine-cli

`ermine-cli` ships in the bundle (`bundle/Ermine.app/Contents/MacOS/ermine-cli`,
`bundle/ermine-cli`) and talks to the instance on the same `ERMINE_DIR` (`docs/RPC.md`):

```sh
ermine-cli :open -t https://example.com      # run a command line; prints its messages
ermine-cli eval 'document.title'             # evaluate in the current pane
ermine-cli tabs                              # index, id, window, panes, url, title
ermine-cli --json call pane.list '{}'        # any method, raw result
ermine-cli events tab.url mode.entered       # stream events until interrupted
```

A second `ermine URL` with the same `ERMINE_DIR` is forwarded to the running instance
(`instance.open`) instead of starting another browser.

### Scripted sessions with `:later`

`:command` arguments run once the first tab exists, and `:later MS command` schedules a
command, so a whole session can be written on the command line:

```sh
ERMINE_DIR=$(mktemp -d) ERMINE_FOREGROUND=1 ERMINE_NEW_INSTANCE=1 ERMINE_TEST_BACKGROUND=1 \
ERMINE_TEST_KEY=$(openssl rand -hex 32) RUST_LOG=ermine=debug \
./bundle/Ermine.app/Contents/MacOS/ermine https://example.com \
    ':later 2000 open -t https://example.org' \
    ':later 4000 tab-close' \
    ':later 6000 quit'
```

On macOS a test instance never touches the login Keychain: `ERMINE_TEST_BACKGROUND=1` (or
`ERMINE_TEST_MOCK_KEYCHAIN=1`) gives Chromium its mock cookie key instead of a Keychain item
per scratch profile (and keeps the window behind the app in front), and the store's key
comes from `ERMINE_TEST_KEY` (64 hex, debug builds) or, for a release build, a throwaway
keychain file in `ERMINE_TEST_KEYCHAIN` (`security create-keychain`, then put the search
list back as it was). The real `~/.ermine` takes neither: with one set its store stays
closed.

On Linux, since 3.6.0, Ermine keeps Chromium's cookie key in the Secret Service of the
session it runs in (`--password-store=gnome-libsecret`), and a test instance
(`ERMINE_TEST_BACKGROUND=1` or `ERMINE_TEST_MOCK_KEYCHAIN=1`, which `tests/smoke.sh`
sets) takes Chromium's fixed key instead, so it adds no item there. Over `ssh` the session
bus is the user's (`$XDG_RUNTIME_DIR/bus`), and so is its keyring: run anything that may
reach the Secret Service (a release build's `store unlock`, `install.sh`, a non-test
instance) under `dbus-run-session` with a keyring of its own, started before anything asks
for it (`printf pw | gnome-keyring-daemon --unlock --components=secrets --foreground &`,
then wait until it owns `org.freedesktop.secrets`), and in a scratch `HOME`.

`tests/keyring-locked.sh [BUNDLE]` starts Ermine the way a user does (no test overrides)
with the login keyring locked, under dwm, each in its own Xvfb, `dbus-run-session`, GNOME
Keyring and scratch home, and checks: no unlock dialog; the store closed with the keyring
line; Chromium on `--password-store=basic` with no cookie database on disk; no focus fight
when another window holds the focus and Ermine moves the focus into its page (CPU ticks and
RSS over 10 s); SIGTERM ends it. `KEYRING_TEST_FOCUS_ONLY=1` leaves the keyring unlocked
and runs only the last two, which also show the fight in builds before the fix. Run it in
a throwaway container, never on the desktop's own session: on megabox, a rootless
`podman run --network none --cpus 6 --memory 12g` with the source tree as its only
mount, as a non-root user inside (Chromium refuses root).

Always end a session with a scheduled `quit` (the smoke test keeps `:later 90000 quit` as
a safety net). Then read the log: `definitive match for ...` for keys, `command line:
...` for commands, `entered ...`/`left ...` for modes.

### Keys on macOS: `cargo xtask keys`

```sh
cargo xtask keys --pid 12345 '<Meta-p>' x '<Escape>'
cargo xtask keys --pid 12345 --delay 300 gg
```

`crates/xtask/src/keys.rs` parses each argument in Ermine's key syntax (with
`ermine_core::keys`, so a test names keys the way a binding does), maps them to ANSI
`kVK_*` codes and posts Quartz key events with `CGEventPostToPid`, 150 ms apart by
default (`--delay`). Only that process receives them, frontmost or not: a background
Ermine runs the keys while you keep typing elsewhere. The terminal (or agent) running the
harness needs the Accessibility permission.

**Never use System Events keystrokes** (`osascript -e 'tell application "System Events"
to keystroke ...'`): they go to whatever app is in front, and have typed into the user's
terminal before.

`--front` is for behaviour that depends on being the active app, such as Cocoa's menu key
equivalents. It activates the process, refuses to send while another app is frontmost,
and stops as soon as focus moves, so a key never lands in someone else's window.

### Keys on Linux: xdotool

Keys and mouse events need a window manager on the Xvfb display (`openbox &`), then:

```sh
xdotool key colon; xdotool type --delay 30 "open https://example.com"; xdotool key Return
import -window root shot.png                 # screenshot (ImageMagick)
```

### Test pages: `tools/testpages`

Static fixtures for hints, menus and links: a portal menu (MUI/Radix style), a
`<dialog>.showModal()` menu, a popover menu, shadow roots, a combobox, a link zoo, a
`<base href>` page and a scroll-locked page, search fields and menus that close on Escape,
and Jenkins's dropdowns and dialogs (`jenkins-*.html`: Jenkins's own code on the tippy.js
and Popper it ships, vendored under `vendor/` with their MIT licences). `index.html` links
them all.

```sh
python3 -I tools/testpages/serve.py [PORT]   # default 8790, binds 127.0.0.1
```

`serve.py` is threaded, and any path with a `/land` segment answers 200 with the title
`landed <path>`, so a test can tell which URL a followed link really loaded; a missing
file is a 404 titled `404 not found <path>` (what an unknown SPA route looks like).

### Auth and certificates: `tools/testserver`

A local stand-in for httpbin and badssl (`tools/testserver/README.md`):

```sh
tools/testserver/gen-certs.sh /tmp/ermine-certs
python3 -I tools/testserver/server.py /tmp/ermine-certs   # http :8781, https :8782
```

`/auth` is a Basic challenge (`user:passwd`); the HTTPS port has a self-signed server
certificate and asks for a client certificate, and the server logs the subject it was
shown. Ermine's test knobs (not part of the interface):

| Variable | Effect |
|---|---|
| `ERMINE_TEST_AUTH=user:pass` | answer every HTTP/proxy auth challenge with these credentials |
| `ERMINE_TEST_CLIENT_CERT=N` | pick the N-th identity Chromium offers for a client certificate request |
| `ERMINE_TEST_IGNORE_CERT_ERRORS=1` | continue past TLS errors (the self-signed test server) |
| `ERMINE_AUTH_SERVER_ALLOWLIST=hosts` | overrides `auth.kerberos.server_allowlist` for `--auth-server-allowlist` |

A client certificate decision sticks to the TLS session, so test a policy change with a
fresh process. The README shows how to offer a client identity from a temporary keychain
on macOS without touching the login keychain.

## Rules

- **Never `pkill` a test instance and start another on the same profile.** Chromium's
  profile lock makes the next start take seconds or hang. End sessions with `:later N
  quit`, `ermine-cli :quit`, or use a fresh `ERMINE_DIR` per run.
- **Use a fresh `ERMINE_DIR`** (`mktemp -d`) for every test run: your own `~/.ermine`
  config, sessions and history stay out of it, and the instance gets its own RPC socket,
  so it never collides with the Ermine you browse with.
- **Test servers must be threaded.** Chromium's preconnect holds a connection to a
  single-threaded `http.server` open, and the real request (a download, a page) never
  starts. `serve.py` and `server.py` use threading servers.
- **Launch by path**, not `open -a Ermine`: Launch Services may pick another copy with
  the same bundle id.
- **A terminal launch detaches.** `ermine` started with a TTY on stderr re-launches
  itself in the background; set `ERMINE_FOREGROUND=1` (or pass `-f`) to keep the process
  you started, its pid and its log on stderr. Tests that need a real terminal launch go
  through a pty (`pty.fork` in Python).
- **Wait for state, do not sleep for it.** See below.

## Writing a smoke check

A check in `tests/smoke.sh` is a command, a condition, and a `pass` or `fail` line.
The helpers the script defines (`cli`, `retry`, `pass` and `fail` at the top, the others
in the section that first needs them, so a new check that uses one must come after it):

| Helper | What it does |
|---|---|
| `cli ARGS...` | `ermine-cli` bounded by `timeout 20`, so a hung browser fails the check, not the run |
| `jcli ARGS...` | `cli --json`, for results to parse with `pyj 'v["id"]'` |
| `retry SECONDS CMD...` | run `CMD` every 0.5 s until it succeeds or the time is up |
| `pass MSG` / `fail MSG` | print the verdict; `fail` counts the failure |
| `eval_is JS VALUE` | `cli eval JS` prints `VALUE` (strings print without quotes) |
| `open_page FILE` | open a test page and wait until it is loaded |
| `event TYPE COND` | wait for a recorded RPC event whose data `d` satisfies `COND` |
| `has_tabs N`, `tab_count_is N`, `width`, `settled_width` | state probes for retries |

A check looks like this:

```sh
# --- my feature: what is checked and why
if cli :my-command arg && retry 10 eval_is 'document.title' 'expected'; then
    pass ":my-command: title is expected"
else
    fail ":my-command: expected title, got: $(cli eval 'document.title')"
fi
```

Put it in the section it belongs to (before `# --- quit`), give the failure message the
state it found, and only `exit` early when the rest of the run cannot work (no socket, no
tab).

**Wait for state to settle.** Everything Ermine does to a page is asynchronous: a command
returns before the renderer has re-laid out, loaded or run the script. Two patterns cover
it:

1. *Wait until a condition holds*: `retry 10 has_tabs 2`, `retry 15 eval_is "..." true`.
2. *Wait until a value stops changing*, when there is no fixed expected value to wait
   for. `settled_width` reads `innerWidth` until two reads a second apart agree:

   ```sh
   settled_width() {
       local a b deadline=$((SECONDS + 10))
       a=$(width)
       while ((SECONDS < deadline)); do
           sleep 1
           b=$(width)
           [[ -n $b && $a == "$b" ]] && break
           a=$b
       done
       echo "$b"
   }
   ```

Commit `34404cb` ("tests: wait for a pane width to settle before using it") is why the
second pattern exists. The pane checks first waited for the width to drop below the full
width after `:pane-new`, then read it once and used it as "the stack pane's width" for
every later comparison. The renderer learns a pane's new size after the resize, so on a
slow machine that read could catch an in-between value (the master's 658 px), and
`:pane-focus left` and `:pane-move 2` failed on 0.31.0 with correct behaviour. Values
that later checks compare against are now read with `settled_width`, and `:pane-move 2`
also waits for the tab count. Whenever one check's output becomes the next check's
expectation, read it settled.
