# Ermine

A keyboard-driven, vim-like browser in the spirit of qutebrowser, written in Rust on top of
Chromium (CEF). Two deliberate differences from qutebrowser:

1. Scripting in **Python, Node and Rust** through an out-of-process RPC API and SDKs, with
   qutebrowser's userscript protocol kept intact.
2. **Corporate SSO that works**: Kerberos/NTLM, client certificates, Okta FastPass, Microsoft
   Entra device compliance, PAC proxies, passkeys.

Status: 0.31.0, interfaces frozen as of 1.0.0 (`docs/INTERFACES.md`); milestones 1 (core browsing), 2 (qutebrowser parity), 3 (RPC and SDKs) and 5 (daily-driver polish) complete, milestone 4 (corporate SSO) at Entra ID device sign-in on macOS (Kerberos allowlists, netrc logins, client certificate rules, proxies, persisted sign-ins before it): RPC socket, `ermine-cli`, Python/Node/Rust SDKs, remote commands, startup scripts, example scripts, plus hints, bookmarks and quickmarks, `:spawn`, userscripts, the external editor, downloads, `ermine://` pages (the start page is a shortcuts grid), greasemonkey, adblock, windows and private windows, caret mode, bookmark folders, hints that reach menus and web components, panes inside tabs. Panes are in RPC, the SDKs and `ermine-cli` too (a tab has its own id and lists its
panes), a which-key sheet and tab bar options. 1.0.0 is ready: it removes the names deprecated on the way to the pane model, changes nothing else, and is released once the checks in `docs/CHECKLIST-1.0.md` pass. qutebrowser's key model, modes, command parser,
all 172 commands and all default bindings are ported to `crates/ermine-core` with the original
tests; the shell runs them on macOS and Linux (X11), with tabs, `config.toml`, completion,
history, sessions, prompts (HTTP auth, certificates, JavaScript dialogs), hints, bookmarks and
quickmarks, `:spawn` with qutebrowser's userscript protocol, the external editor, downloads and
the `ermine://` pages (help, settings, bindings, history, log, version), greasemonkey scripts,
host/EasyList request blocking, multiple and private windows, and caret mode.
`CHANGELOG.md` lists what works and what does not; `CLAUDE.md` has the architecture and the
hard-won rules.

1.0.0 waits on a few checks only the user can make: Entra sign-in on the work Mac, a signed
install, `ermine --check-config` against the real config, a day on panes, the work sites
and a green CI run. `docs/CHECKLIST-1.0.md` lists them with the steps
and what passing looks like; the draft `[1.0.0]` section of `CHANGELOG.md` lists what 1.0.0
removes.

Everything in this repository is Rust. The web engine is Chromium (via CEF), loaded as a
binary the same way qutebrowser loads QtWebEngine; on Linux the shell also calls two GLib
functions that libcef itself depends on. The Python script under `tools/testserver` is a
development aid only.

## Install

Requirements: macOS (Apple silicon) or Linux (x86_64, X11 or XWayland), and the GitHub CLI
logged in (`brew install gh && gh auth login`); the repository is private, so release
downloads need it. Building from source needs Rust 1.85+, CMake and Ninja (`brew install
cmake ninja`; Arch: `pacman -S cmake ninja`).

### From a release

```sh
VERSION=0.31.0
TRIPLE=$(rustc -vV 2>/dev/null | awk -F': ' '/^host:/ { print $2 }')   # or aarch64-apple-darwin
gh release download v${VERSION} --repo dhishumb/ermine -p "*${TRIPLE}.tar.gz*"
shasum -a 256 -c ermine-${VERSION}-${TRIPLE}.tar.gz.sha256
tar xzf ermine-${VERSION}-${TRIPLE}.tar.gz
cd ermine-${VERSION}-${TRIPLE}
ERMINE_BUNDLE=. ./scripts/install.sh            # first-time install
# or
ERMINE_BUNDLE=. ./scripts/install.sh --upgrade  # bundle-only update, config untouched
```

`install.sh` installs `Ermine.app` to `/Applications` and a launcher to `~/.local/bin/ermine`
on macOS, or the bundle to `~/.local/lib/ermine` with a symlink in `~/.local/bin` and a
desktop entry on Linux. It warns if `~/.local/bin` is not on your `PATH`. On macOS it also
signs the bundle with a self-signed identity, `ermine-codesign`, so privacy grants
(Downloads, camera, microphone) survive upgrades: the first install creates it in your
login keychain and macOS asks once for your login password to trust it, later installs
reuse it. `ERMINE_SKIP_CODESIGN=1` leaves the bundle unsigned;
`codesign -dv /Applications/Ermine.app 2>&1 | grep Authority` shows the signature. `PREFIX`, `ERMINE_APP_DIR`,
`ERMINE_DIR`, `ERMINE_SKIP_CODESIGN=1` and `ERMINE_FORCE=1` are documented in
`scripts/install.sh --help`.

```sh
ermine --version    # -> ermine 0.31.0
ermine              # or: open -a Ermine
```

Quit Ermine before upgrading: Chromium launches helper processes from the bundle on demand,
and the installer refuses to swap the bundle under a running instance.

### Build from source

```sh
git clone https://github.com/dhishumb/ermine.git
cd ermine
git checkout v0.31.0
./scripts/install.sh                      # cargo xtask bundle --release, then installs
SKIP_BUILD=1 ./scripts/install.sh --upgrade   # later: reuse bundle/
```

The first build downloads CEF (~200 MB) and compiles its C++ wrapper. For development:

```sh
cargo xtask bundle                                            # debug bundle
./bundle/Ermine.app/Contents/MacOS/ermine https://example.com # macOS
./bundle/ermine https://example.com                           # Linux
cargo test -p ermine-core                                     # ported qutebrowser tests
```

## First five minutes

The bindings are qutebrowser's; `<Space>?` or `F1` lists them all, searchable (`:keys`).
`o` opens the command line with `:open `, `O` the same in a
new tab, `:` an empty command line; `Enter` runs it, `Esc` leaves. `j`/`k`/`gg`/`G` scroll,
counts work (`5j`), `H`/`L` go back and forward, `r` reloads, `yy` yanks the URL, `+`/`-`/`=`
zoom, `/` searches with `n`/`N`, `i` enters insert mode (also entered automatically when a text
field takes focus), `Esc` returns to normal. Tabs: `J`/`K` next and previous, `d` close, `u`
undo, `g0`/`g$` first and last, `gm`/`gl`/`gr` move, `co` keep only this one, `gC` clone, click
a tab to select it. `f` shows hint labels on everything clickable; type one to follow it
(`F` in a new tab, `;y` yanks the link, `;o` puts it on the command line, `;i` hints images,
`gi` focuses the first input, `gI` the text field of an open menu, dialog or dropdown, `;r`
opens links in background tabs until `Esc`). Hints reach into web components (shadow DOM)
and above `<dialog>` and popover menus; `j`/`k` scroll the page's own scrolling area when the
window itself does not scroll.
`:hint --mode number links` numbers them and lets you type the link text to narrow down.
`m` saves the page as a quickmark (you name it), `b` loads one, `M` bookmarks the page, `gM`
bookmarks it in a folder (`Work/Jira`; completion lists the folders), `gb` loads a bookmark
(typing a folder name finds what is in it), `Sq` lists both, folders collapsible, with a
filter box and move/delete links. `:bookmark-move`, `:bookmark-folder-rename` and
`:bookmark-folder-del` organize them. If you want another browser's bookmarks,
`:bookmark-import` brings them in with their folders (`chrome`, `firefox-html` for any
browser's HTML export, `qutebrowser`); it is optional, nothing needs it.
qutebrowser's `quickmarks` file drops into `~/.ermine/` unchanged, and its `bookmarks/urls`
is read once into `~/.ermine/bookmarks.toml`. `:spawn mpv {url}` runs a program, `:spawn --userscript
qute-pass` runs a qutebrowser userscript from `~/.ermine/userscripts/` (the `QUTE_*` protocol
is unchanged), `:edit-text` opens the focused field in your editor, `:config-edit` (`⌘,`,
Linux `Alt+,`) the config file. The editor is `editor.command`; while that is still
qutebrowser's `gvim` default, Ermine takes `$VISUAL` or `$EDITOR` (read from the login shell
when started from the Dock), gives `code`/`zed`/`subl` their wait flag, opens a terminal
editor such as `nvim` in a new Ghostty window, and falls back to TextEdit (`xdg-open` on
Linux). `;d` downloads a link, `gd` the page; the downloads bar shows progress, `ad`
cancels, `cd` clears, `:download-open` opens the last one. `:help`, `:help :open`,
`:help tabs.position`, `:history`, `:messages` and `:version` open `ermine://` pages. Run
`:adblock-update` once to fetch the block lists; drop greasemonkey scripts into
`~/.ermine/greasemonkey/`. `:open -w` opens a window, `:open --private` a private one, `v`
enters caret mode (`v` again selects, `y` yanks).
In the command line, `Tab` and `Shift-Tab` walk the completion menu
(commands, settings and their values, tabs, URLs, quickmarks, bookmarks, browsing history), `Up`/`Down` walk the
command history. `:session-save` and `:session-load` keep sets of tabs; with `[auto_save]
session = true` in the config the open tabs come back on the next start.
`;;` chains commands and `{url}` expands in arguments. `:quit` or Cmd-Q quits.

A tab can hold several pages side by side, plyterm's panes: `⌘d` (Linux: `Alt+d`, as for
every `⌘` chord here) opens a pane in the current tab, dwm style, a master column on the
left and a stack on the right. `⌘hjkl` (or `⌘⇧←↓↑→`) move between panes and `⌘n` cycles,
`⌘w` closes a pane, `⌘z` zooms the focused one to the whole tab and back (the others stay
open), `⌘⏎` swaps it with the master, `⌘←`/`⌘→` resize the master column. `⌘p` and one
letter are the pane group: `n`/`s` new, `x` close, `z` zoom, `p` promote, `=`/`-` more or
fewer masters, `t` tile or monocle, `b` breaks the pane out into its own tab, `m` moves it
to another tab (`⌘p m 2`), and `:tab-merge 2` pulls tab 2's panes in; `;p` follows a link
into a new pane. `⌘t` and one letter
are the tab group: `n` new, `x` close (also `⌘x`), `h`/`l` previous/next (also `⌘[`/`⌘]`),
`1`–`9` jump (also `⌘1`–`⌘9`; `9` is the last), `r` rename, `H`/`L` move. `⌘?` lists every
binding, `⌘:` opens the command line. The pane chords work in insert mode too, except the
ones a text field needs (`⌘x`, `⌘c`, `⌘v`, `⌘z`, `⌘a`, `⌘⏎`, `⌘` with arrows). `<Space>`
has a subset: `t` zooms, `h`/`j`/`k`/`l` move, `m` goes to the master, `<Return>` swaps
with it, `,`/`.` resize, `i`/`d` more or fewer masters. Sessions keep the panes.
`:tab-select` completion and `ermine://tabs` list each tab's panes under it; choosing
`2.3` (`:tab-select 2.3`) focuses the third pane of tab 2.
From a terminal, `ermine` returns at once and logs to `~/.ermine/ermine.log` (`-f` keeps it
attached). Pages see your desktop's dark or light mode (`colors.webpage.preferred_color_scheme`).
Commands can be given on the command line and run once the first tab exists, which also makes
a scripted session: `ermine https://example.com ':open -t https://example.org' ':later 3000
tab-prev'`. While Ermine runs, `ermine URL` from a terminal opens the URL in it (per
`new_instance_open_target`) instead of starting a second browser.

## Scripting

A running Ermine listens on a Unix socket (JSON-RPC, one line per message; see
`docs/RPC.md`). `ermine-cli` is the command-line client:

```sh
ermine-cli :open -t https://example.com     # any command line
ermine-cli tabs                             # list tabs: index, id, window, panes, url, title
ermine-cli panes                            # the current tab's panes: index, pane id, url
ermine-cli pane-open https://example.org    # a pane beside the page; pane-move ID new
ermine-cli eval 'document.title'            # JavaScript in the current pane
ermine-cli text                             # the page's text
ermine-cli set tabs.position bottom -t      # settings
ermine-cli events tab.* command             # stream events
```

Scripts can add commands and bindings, in Python (`sdks/python`, standard library only),
Node (`sdks/node`) or Rust (the `ermine-rpc` crate):

```python
import ermine
e = ermine.connect()

@e.command("hello", args=["name"])
def hello(inv):
    return f"hello {inv.args[0]}"            # :hello world shows it in the statusbar

e.bind(",h", "hello you")                    # session-only binding
e.wait()
```

`startup = ["python3 ~/.ermine/config.py"]` in `config.toml` runs such scripts when
Ermine starts (any executable; the socket is in `ERMINE_RPC_SOCKET`). Commands and
bindings a script registered disappear when it exits. `examples/` has ready-made ones:
tab search, `pass` form filling, a reader view and a Claude summary, tab sorting in Rust.

## Corporate sign-in

`docs/SSO.md` covers what works today: Kerberos/NTLM allowlists
(`auth.kerberos.server_allowlist`), logins from `~/.netrc`, client certificate rules
(`auth.client_cert.rules`), proxies and PAC scripts (`content.proxy`), enterprise CAs
through the platform trust store, which sites keep their sign-in across restarts
(`auth.cookies.persist_session`), and Entra ID device sign-in through the macOS
Enterprise SSO extension (`ermine://sso` shows what it answered). Okta FastPass and Entra ID device sign-in are next.

## Configuration

`~/.ermine/config.toml` uses qutebrowser's setting names (all 354 of them, with the same
types and defaults). `ERMINE_DIR` relocates the directory. Everything is optional.

```toml
"content.javascript.enabled" = true      # dotted keys ...
[tabs]                                    # ... or nested tables
wrap = false
position = "top"
[tabs.new_position]
unrelated = "last"
[url]
start_pages = ["https://start.duckduckgo.com/"]  # default: ermine://start (shortcuts)
[url.searchengines]
DEFAULT = "https://duckduckgo.com/?q={}"
gh = "https://github.com/search?q={}"     # :open gh ermine browser
[bindings.normal]
",t" = "tab-next"
"d" = "null"                              # disable a default binding
[bindings.key_mappings]
"<Ctrl-6>" = "<Ctrl-^>"
[editor]
command = ["kitty", "nvim", "{file}", "+normal {line}G{column0}l"]
[downloads.location]
directory = "~/Downloads"
prompt = false
[content.blocking]
method = "adblock"                        # hosts, adblock, both
whitelist = ["*://*.corp.example.com/*"]
[hints]
chars = "arstdhneio"                      # Colemak home row
mode = "letter"                           # letter, number, word
[hints.selectors]
video = ["video", "a[href$='.mp4']"]      # :hint video yank
[[pattern]]                               # per-site overrides, Chromium match patterns
match = "*://*.corp.example.com/*"
"content.javascript.enabled" = false
```

At runtime: `:set tabs.wrap false`, `:set tabs.wrap?`, `:set tabs.wrap!`, `:set -t` for the
session only, `:set -u *://example.org/* content.javascript.enabled false` per site,
`:config-cycle tabs.position top bottom`, `:bind ,x open example.org`, `:unbind d`,
`:config-unset`, `:config-diff`, `:config-source` to reload. Persistent changes are written to
`~/.ermine/autoconfig.toml` and loaded after `config.toml` on the next start; `config.toml`
itself is never rewritten. Values are validated against qutebrowser's types, so a typo in a
name or a value is refused with the allowed values. `ermine --check-config` checks both
files without starting the browser: names removed in 1.0.0 (with what to write instead),
unknown names, refused values, and bindings to commands that do not exist (exit 1 if it lists anything).

## Documentation

- `docs/INTERFACES.md`: what stays stable from 1.0.0 (config, commands, RPC, command line).
- `docs/RPC.md`: the RPC methods and events, `ermine-cli`, the SDKs.
- `docs/SSO.md`: corporate sign-in.
- `docs/RELEASING.md`: versioning and the release ritual.
- `docs/CHECKLIST-1.0.md`: the checks before 1.0.0 that only the user can make.
- `CHANGELOG.md`: what changed in each release.

## Layout

- `crates/ermine-core`: engine-agnostic core (keys, modes, commands), no I/O.
- `crates/ermine-app`: the browser: CEF bootstrap, winit loop, egui chrome, command execution.
- `crates/ermine-rpc`: the RPC protocol, socket rule and blocking client (the Rust SDK).
- `crates/ermine-cli`: `ermine-cli`, the command-line client.
- `sdks/python`, `sdks/node`: the Python and Node SDKs (no dependencies).
- `examples/`: remote-command scripts in Python, Node and Rust.
- `crates/xtask`: `cargo xtask bundle [--release]`.
- `scripts/`: `install.sh`, `release.sh`. `docs/RELEASING.md` is the release ritual.
- `tools/testserver`: local HTTP/TLS server for the SSO request hooks.

## License

GPL-3.0-or-later. `ermine-core` is a port of qutebrowser modules and their tests, and the
command table and default bindings are generated from qutebrowser's documentation and
configuration; qutebrowser is GPL-3.0, so this repository is too.
