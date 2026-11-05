# Ermine's interfaces

What Ermine keeps stable. These interfaces are frozen as of 1.0.0 and follow semantic
versioning as `docs/RELEASING.md` defines it: a minor release may add to them, only a
major release removes or renames something or changes what it means. Anything not listed
here, and everything under [Not promised](#not-promised), may change in any release.

Every change to this list is called out in `CHANGELOG.md`. `tools/check-interfaces.py`
(a release gate) checks this file and `docs/RPC.md` against the code in both directions.

## Home directory

`~/.ermine/`, or `$ERMINE_DIR`. Not XDG.

| Path | What | Written by Ermine |
|---|---|---|
| `config.toml` | the user's configuration (below) | never, but for a starter of commented-out examples when it is missing, and once (1.14.1) the starter's commented-out plugin section when it has none |
| `config.example.toml` | that starter as this version writes it, never read | yes, at every start when it differs |
| `extras.toml` | the bundled `ermine-extras`' settings (`extras/README.md`) | once, every key commented out, when it is missing |
| `autoconfig.toml` | `:set` / `:bind` overrides, loaded after `config.toml` | yes |
| `sessions/<name>.toml` | sessions; `_autosave` (`auto_save.session`), `_restart` (`:restart`) and `_upgrade` (`install.sh --upgrade`) are Ermine's | yes |
| `quickmarks` | qutebrowser format: one `name url` per line | yes |
| `bookmarks.toml` | bookmarks with folders (below) | yes |
| `bookmarks/urls` | qutebrowser's format, read once into the top level while `bookmarks.toml` does not exist | never |
| `history.sqlite` | browsing history, qutebrowser's schema | yes |
| `userscripts/` | `:spawn --userscript` looks here first, then qutebrowser's directories | never |
| `greasemonkey/` | user scripts (`*.js`), then qutebrowser's directory | never |
| `ermine.log` | the log when Ermine detached from a terminal; appended to, and since 2.0.0 it keeps the last hour (error and panic records a day), as `cache/cef/cef.log` does | yes |
| `cache/` | Chromium's profile (`cache/cef/`), downloads parked by a dismissed prompt | yes |

Since 2.0.0 the home directory and everything in it is the user's alone: Ermine runs with
the umask 077 and at every start takes group and other permissions off whatever it finds
there (directories 0700, files 0600, an executable keeps its owner's execute bit; links
are not followed). `cache/.private` records that `cache/` was walked once.

`bookmarks.toml` is TOML with two arrays of tables. `[[folder]]` has `path`, a folder path
like `"Work/Jira"` (segments separated by `/`); every folder is listed, in display order,
so empty folders are kept. `[[bookmark]]` has `url`, `title`, `folder` (a path, `""` for
the top level; a folder named only here exists too), `added` (an RFC 3339 date-time;
a string is accepted when reading) and, since 1.18, `key` (the bookmark's own
`:bookmark-jump` key, written only when it has one; a key that is not lowercase, clashes
with an earlier one in its folder or is no key at all is dropped with a warning when
reading). Unknown keys are ignored. Ermine writes the file
through a temporary file and a rename, and never writes it when it could not read it.

Ermine 1.x reads the files that any earlier 1.x wrote. The contents of `cache/`, and the
files Ermine keeps in the home directory for itself (`runtime/`, `blocked-hosts`,
`adblock-cache.dat`, `safety-lists.dat`, `config-offered`, `passwords-never`), are not part
of the interface. Saved logins are not in the home directory at all: they live in the
system's secret store (the macOS Keychain, the Linux Secret Service), and how Ermine names
its items there is not promised either.

## Configuration

`config.toml` and `autoconfig.toml` are TOML. Keys are setting names, dotted
(`"tabs.position" = "top"`) or as nested tables (`[tabs]` `position = "top"`); values are
checked against the setting's type. Besides settings:

- `[bindings.<mode>]` tables: `"keys" = "command line"` (sugar for `bindings.commands`;
  `"null"` disables a default binding).
- `[[pattern]]` tables: `match = "<Chromium match pattern>"` plus settings that support
  per-URL overrides.
- `startup = ["command", ...]`: executables run once the first tab exists, with
  `ERMINE_RPC_SOCKET` and `ERMINE_DIR` in their environment.

### Settings

All of qutebrowser's settings (`configdata.yml`: 354 names, with qutebrowser's types and
allowed values) are accepted under qutebrowser's names. Defaults are qutebrowser's except
`url.default_page` and `url.start_pages` (`ermine://start`) and `content.cookies.accept`
(`no-3rdparty`). Settings Ermine does not act
on are accepted all the same, so a qutebrowser configuration translated to TOML loads.
The one exception is a value Ermine cannot draw: `tabs.position` `left` and `right`
(vertical tab bars) are refused with a message, and the previous value stays.

Ermine's own settings (`EXTRA` in `tools/gen-settings.py`):

| Setting | Type | Default |
|---|---|---|
| `panes.layout` | `tile` or `monocle` (layout of a new tab) | `tile` |
| `panes.ratio` | float, 0.1–0.9 (master share of a new tab) | `0.55` |
| `panes.masters` | int, 1–8 (master panes of a new tab) | `1` |
| `panes.new_position` | `stack` or `master` (where `pane-new` puts a pane) | `stack` |
| `panes.borders` | bool (gaps and a focus border between a tab's panes) | `true` |
| `auth.cookies.persist_session` | list of URL patterns | `[]` |
| `auth.kerberos.server_allowlist` | list of hosts / wildcards | `[]` |
| `auth.kerberos.delegate_allowlist` | list of hosts / wildcards | `[]` |
| `auth.netrc.enabled` | bool | `true` |
| `auth.client_cert.select` | `ask`, `auto` or `never` | `ask` |
| `auth.client_cert.rules` | list of `{pattern, subject?, issuer?}` | `[]` |
| `auth.entra.enabled` | bool | `true` |
| `auth.entra.authorities` | list of hosts | the Entra authorities |
| `content.tracking_params` | list of query parameter names, `prefix*` allowed, per-site (taken out of navigations' URLs) | Brave's query filter list |
| `content.fingerprinting` | `standard`, `strict` or `off`, per-site, matched on the page in the tab (canvas, WebGL and audio readback with per-site noise, fewer hardware and version details) | `standard` |
| `content.https_upgrade` | bool, per-site (`false` keeps a host on http; Chromium's HTTPS-Upgrades) | `true` |
| `content.javascript.jit` | bool, per-site (V8's JIT compilers; `false` runs the site `--jitless`) | `true` |
| `content.viewer.json` | bool, per-site (JSON documents shown pretty-printed, Raw toggle) | `true` |
| `content.viewer.markdown` | bool, per-site (Markdown documents shown rendered, Raw toggle) | `true` |
| `tabs.discard.after` | int, minutes, per-site (background tabs unused this long are discarded; `0` never) | `30` |
| `extras.enabled` | bool (start the bundled `ermine-extras`: `:jump`, `:prs`, `:term`) | `true` |
| `chromium.components.enabled` | bool (Chromium's component updater: Widevine, CRLSet and others from `update.googleapis.com`; since 2.0.0) | `false` |
| `chromium.update_check.enabled` | bool (once a day, ask Google's version history API whether Chrome stable is ahead of Ermine's Chromium) | `true` |
| `content.retention.forget_after` | int, minutes (a site's cookies, storage and history are forgotten this long after its last page closed; `0` never) | `0` |
| `content.retention.keep` | list of domains (each with its subdomains, never forgotten) | `[]` |
| `content.safety.lists` | list of block list URLs (https, or local files): phishing and malware sites stopped by a warning page | malware-filter's phishing and online URLhaus lists |
| `content.safety.lookalike` | bool, per-site (warn before a domain that imitates a well-known or often visited one) | `true` |
| `content.safety.signin` | bool, per-site (warn on a page dressed as Microsoft's sign-in on a host that is not Microsoft's) | `true` |
| `content.safety.signin_hosts` | list of domains (the organisation's own sign-in hosts, never warned about) | `[]` |
| `content.safety.clipboard` | bool, per-site (clipboard writes only with user activation; a command copied for the Run box or a terminal is taken back with a warning) | `true` |
| `content.safety.allow` | list of domains (each with its subdomains, no warning stops them) | `[]` |
| `window.fullscreen` | bool (every window opens fullscreen) | `false` |
| `passwords.save` | bool, per-site (offer to save a login after a sign-in; the password goes into the OS secret store) | `true` |
| `colors.theme` | `ermine`, `light`, `catppuccin-mocha`, `catppuccin-latte`, `gruvbox-dark`, `gruvbox-light`, `nord` or `tokyo-night` (the chrome's and the `ermine://` pages' colours; `colors.*` values you set win) | `ermine` |

New settings may arrive in minor releases with defaults that keep the old behaviour.
`docs/SSO.md` describes the `auth.*` settings. The setting names 1.0.0 removed are listed
under [Removed in 1.0.0](#removed-in-100).

## Commands

qutebrowser's command names, arguments and flags (`crates/ermine-core/src/commands.rs`,
generated from qutebrowser's documentation), `:later`, `;;` chaining, the `{url}`-style
variables (`{url}`, ...) and the default aliases. Ermine's own commands: `keys`,
`focus-input`, `frame-focus [next|prev|main]` (since 1.15.0; `]f`, `[f`, `gF`), for
bookmark folders `bookmark-move` (asks for the folder when none is given),
`bookmark-folder-new`, `bookmark-folder-rename`, `bookmark-folder-del`,
`bookmark-import` (`chrome`, `firefox-html`, `qutebrowser`), the bookmark picker
`bookmark-jump` (since 1.18; `<Space>b`; `-t`, `-b`, `-w` as for `bookmark-load`) and `bookmark-key [-u/--url URL] [KEY]`
plus
`bookmark-add`'s `-f/--folder` and `-F/--ask-folder` (bound to `gM`), and the pane
commands. A tab has one or more panes (one web view each); commands that act on the
page act on the focused pane of the current tab, `tab-*` commands on whole tabs:

- `pane-new [URL]`, `pane-close [-f]`, `pane-focus [left|right|up|down|next|prev|master]`
  (count repeats), `pane-zoom`, `pane-layout tile|monocle|toggle`, `pane-promote`,
  `pane-ratio [N|+|-]`, `pane-masters [N|+|-]`, `pane-break`, `pane-move [INDEX|new]`
  (asks without an index), `pane-rename [NAME]`;
- `tab-merge [INDEX]` (asks without an index), `tab-rename [NAME]`;
- `tab-discard [INDEX] [-a/--all]`: unload a background tab's pages (they load again when
  shown); without an index the least recently used tab the discard rules allow;
- `retention-forget [DOMAIN]`: forget a site's cookies, storage and history now (a host
  stands for its registrable domain; kept hosts are spared); without a domain every site
  neither kept nor open;
- `open --pane` (`-P`) opens in a new pane of the current tab; the hint target `pane`
  (`;p`, `hint links pane`) opens a link's resolved URL the same way;
- the hint target `caret` puts the caret at the start of the element's text and enters
  caret mode; the hint group `text` (built in unless `hints.selectors` defines one)
  labels each element that has text of its own (`;c`, `hint text caret`);
- `selection-toggle --on` (`-o`) starts a selection and never stops one (caret mode's
  Shift-arrows);
- `password-fill [-u/--username-only]` (bound to `<Ctrl-Shift-L>` in normal and insert
  mode), `password-save`, `password-delete [ORIGIN] [USERNAME]` and
  `password-never [ORIGIN] [-r/--remove]`: saved logins, kept in the OS secret store and
  filled only into a frame of the login's exact origin;
- `tab-select TAB.PANE` (`2.3`: the third pane of tab 2) focuses that pane and its tab,
  as the tab completion and `ermine://tabs` list them; a substring focuses the first pane
  whose title or URL contains it.

Sessions (`~/.ermine/sessions/*.toml`) keep panes: a tab with more than one pane (or a named
pane) adds `panes = [{url, title, name?}]`, `focused`, `layout`, `ratio` and `masters`; its
`url`/`title` stay the focused pane's, and a single-pane tab is written as before, so
sessions from older versions load as single-pane tabs. Since 1.4 each window also has
`geometry = {x, y, width, height}` (outer position and inner size in logical pixels; the
first window's at the top level, the others' in their `[[windows]]` entry), optional on
reading. `ermine ':session-load NAME'` with no URL opens that session in place of the
start page. A loaded session's background tabs open discarded and load when first shown.

Not promised: the commands listed in `NOT_IMPLEMENTED` in `crates/ermine-app/src/shell.rs`
(hidden from completion; they report that they are not implemented), and the wording of
statusbar messages.

Default key bindings may grow in minor releases; a changed or removed default binding is
called out under `Upgrading` in the CHANGELOG. User bindings always win.

Userscripts get qutebrowser's `QUTE_*` environment plus `ERMINE_VERSION`.

## RPC

The protocol is version 1: `PROTOCOL_VERSION` in `crates/ermine-rpc/src/lib.rs` and in
both SDKs, `protocol` in the `version` method's result. `docs/RPC.md` is the reference;
all of it is promised:

- the socket path rule (`$ERMINE_RPC_SOCKET`, else `<runtime>/ermine-<uid>/<fnv1a64 of the
  home directory>.sock`), modes 0700/0600, one socket per home directory;
- the framing (JSON-RPC 2.0, one object per line) and the error codes (`-32000` to
  `-32003` besides the standard ones);
- every method in the table, with its parameters and result fields, and the `tab`, `pane`
  and `bookmark` objects;
- the pane model as RPC shows it: a tab has its own id (a counter from 1, unique across
  windows) and one or more panes; a pane has its own id too (a counter from 1, unique
  across windows, kept while the pane is discarded and loaded again). A `tab` object's
  `url`, `title`, `loading` and `discarded` are its focused pane's, and methods that act
  on a page take `pane` and default to the tab's focused pane;
- the method namespaces as they are (`tab.*`, `pane.*`, `window.*`, `command.*`,
  `page.*`, `js.*`, `prompt.*`, `message.*`, `config.*`, `instance.*`, `bookmark.*`, and the
  plural `keys.*` and `events.*`), `version` and `quit`;
- every event type and its data;
- the remote command contract: `command.register`, the `command.invoke` request
  (`name`, `args`, `flags`, `raw_args`, `count`, `tab`) and its `{messages}` answer;
- qutebrowser's IPC JSON accepted as `instance.open`.

Within version 1, new methods, new optional parameters, new result fields and new event
types may appear in minor releases, so clients must ignore fields they do not know. Removing or
changing any of the above bumps `PROTOCOL_VERSION` and Ermine's major version.

SDKs: the Rust crate `ermine-rpc` (`Client`, `socket_path`, `messages_of`), the Python
module `ermine` (`sdks/python/ermine.py`, package `ermine-sdk`: `connect`, `Ermine`,
`RpcError`, `Invocation`) and the Node package `ermine-sdk` (`sdks/node`: `connect`,
`Ermine`, `RpcError`, `socketPath`, `PROTOCOL_VERSION`), with the methods their READMEs
list.

`ermine-cli`: the subcommands in its `--help` (`:COMMAND`, `URL...`, `tabs`, `current`,
`panes`, `pane-open`, `pane-close`, `pane-focus`, `pane-move`, `bookmarks`,
`open`, `close`, `focus`, `eval`, `text`, `html`, `selection`, `get`, `set`, `message`,
`ask`, `events`, `call`, `version`, `socket`), `-s/--socket`, `--json` (the raw result)
and the exit status (0, 1 the browser reported an error, 2 usage or connection error).
The human-readable output is for people; scripts use `--json`.

## Command line and environment

```
ermine [-f|--foreground] [URL...] [:command ...]
ermine -V|--version
ermine --check-config
ermine -h|--help
```

URLs open in tabs in order, `:command` arguments run once the first tab exists; while an
Ermine runs on the same home directory, the arguments go to it (`instance.open`).

`ermine --check-config` reads `config.toml` and `autoconfig.toml` without starting the
browser and lists, one per line, parse errors, names removed in 1.0.0 (with what
replaces them), unknown settings, refused values, and bindings to unknown or removed
commands. It exits 0 when it lists nothing and 1 otherwise; the wording of the lines is
not promised.

| Variable | Effect |
|---|---|
| `ERMINE_DIR` | the home directory |
| `ERMINE_RPC_SOCKET` | the socket path (server and clients) |
| `ERMINE_FOREGROUND` | stay attached to the terminal, like `-f` |
| `ERMINE_NEW_INSTANCE` | start a new instance instead of handing the arguments over |

Not promised: `ERMINE_TEST_AUTH`, `ERMINE_TEST_CLIENT_CERT`,
`ERMINE_TEST_IGNORE_CERT_ERRORS`, `ERMINE_TEST_ENTRA_AUTHORITY`, `ERMINE_AUTH_SERVER_ALLOWLIST`,
`ERMINE_CHROMIUM_CHECK_URL`, `ERMINE_CHROMIUM_CHECK_NOW`, `ERMINE_TEST_RETENTION_SECONDS`, `ERMINE_TEST_BACKGROUND`,
`ERMINE_TEST_PASSWORD_STORE` (a plain-text password store, tests only),
`ERMINE_TEST_KEYCHAIN` (a throwaway keychain file instead of the default one, macOS tests),
`ERMINE_TEST_MOCK_KEYCHAIN` (Chromium's mock cookie key instead of a login Keychain item,
macOS tests; `ERMINE_TEST_BACKGROUND` implies it)
(test knobs),
`ERMINE_BENCH_LISTS` (a benchmark's input), and `RUST_LOG` filters.

## Pages

These `ermine://` URLs exist (`qute://` is an alias): `start`, `bookmarks`, `tabs`,
`history`, `version`, `log`, `plainlog`, `settings`, `bindings`, `configdiff`, `help`,
`back`, `spawn-output`, `sso`, `retention`, `themes`, `warning`, `security`, `passwords`. Their
content and layout are not promised.

## Removed in 1.0.0

The names deprecated on the way to the pane model are gone; Ermine keeps them only to say
what replaced them. A removed setting in `config.toml` or `autoconfig.toml` (dotted,
nested or in `[[pattern]]`) is skipped with a startup warning
(`<old> was removed in 1.0.0; use <new>`) and the rest of the file applies; `:set` and
RPC `config.get`/`config.set` refuse it with the same sentence. A removed command does
not run: the command line, a binding or an alias that names it reports the sentence, and
a binding to one also warns at startup. `ermine --check-config` lists both. The table is
`REMOVED` in `crates/ermine-core/src/removed.rs`; the messages' wording is not promised.

| Removed name | Use instead |
|---|---|
| `auth.netrc` | `auth.netrc.enabled` |
| `content.cookies.persist_session` | `auth.cookies.persist_session` |
| `tabs.tile.ratio` | `panes.ratio` |
| `tabs.layout` | `panes.layout` (the layout of a new tab); `pane-zoom` shows one pane at a time |
| `tabs.tile.panes` | nothing: tabs are no longer tiled, a tab has its own panes (`pane-new`) |
| `tile-focus` | `pane-focus` |
| `tile-zoom` | `pane-promote` |
| `tile-ratio` | `pane-ratio` |
| `tile-toggle` | `pane-layout toggle` |
| `tile-count` | nothing: remove the binding; panes are opened with `pane-new` |

RPC: a pane id given where a tab id is expected (`id` of `tab.close`, `tab.focus`,
`js.eval`, `page.*`; `tab` of `pane.*`) no longer names the pane's tab; it is answered
`-32003` "no tab with id N". Up to 0.28 a tab's id was its focused pane's browser id;
use the tab's `id` from `tab.list`, or `pane` to name a page.

## Not promised

- The page scripts in `crates/ermine-app/src/js` and the globals they install.
- The `__ermine:` console-message protocol between page scripts and the browser.
- How Ermine uses DevTools and CEF internally.
- The log format (`ermine.log`, `ermine://log`) and statusbar wording, including the
  `ermine_perf` lines `tools/perf.py` reads, and that script's metrics.
- The egui chrome: how the tab bar, statusbar, completion and prompts look.
- `cache/` and the other private files named above.

## Breaking changes

Made only in a major release, never silently:

1. The major version goes up (`docs/RELEASING.md`).
2. The CHANGELOG section for that release has an `Upgrading` part that names every
   broken interface and says what to do (rename a setting, change a script).
3. An incompatible RPC change also bumps `PROTOCOL_VERSION`; a client compares it with
   `version`'s `protocol`.
