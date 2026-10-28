# Ermine's interfaces

What Ermine keeps stable from 1.0.0 on. Everything listed here follows semantic versioning
as `docs/RELEASING.md` defines it: a minor release may add to it, only a major release
removes or renames something or changes what it means. Anything not listed here, and
everything under [Not promised](#not-promised), may change in any release.

The list was frozen at 0.24.0; until 1.0.0 it may still be corrected, and every change to
it is called out in `CHANGELOG.md`. `tools/check-interfaces.py` (run by CI) checks this
file and `docs/RPC.md` against the code in both directions.

## Home directory

`~/.ermine/`, or `$ERMINE_DIR`. Not XDG.

| Path | What | Written by Ermine |
|---|---|---|
| `config.toml` | the user's configuration (below) | never |
| `autoconfig.toml` | `:set` / `:bind` overrides, loaded after `config.toml` | yes |
| `sessions/<name>.toml` | sessions; `_autosave` (`auto_save.session`) and `_restart` (`:restart`) are Ermine's | yes |
| `quickmarks` | qutebrowser format: one `name url` per line | yes |
| `bookmarks.toml` | bookmarks with folders (below) | yes |
| `bookmarks/urls` | qutebrowser's format, read once into the top level while `bookmarks.toml` does not exist | never |
| `history.sqlite` | browsing history, qutebrowser's schema | yes |
| `userscripts/` | `:spawn --userscript` looks here first, then qutebrowser's directories | never |
| `greasemonkey/` | user scripts (`*.js`), then qutebrowser's directory | never |
| `ermine.log` | the log when Ermine detached from a terminal | yes |
| `cache/` | Chromium's profile (`cache/cef/`), downloads parked by a dismissed prompt | yes |

`bookmarks.toml` is TOML with two arrays of tables. `[[folder]]` has `path`, a folder path
like `"Work/Jira"` (segments separated by `/`); every folder is listed, in display order,
so empty folders are kept. `[[bookmark]]` has `url`, `title`, `folder` (a path, `""` for
the top level; a folder named only here exists too) and `added` (an RFC 3339 date-time;
a string is accepted when reading). Unknown keys are ignored. Ermine writes the file
through a temporary file and a rename, and never writes it when it could not read it.

Ermine 1.x reads the files that any earlier 1.x wrote. The contents of `cache/`, and the
files Ermine keeps in the home directory for itself (`runtime/`, `blocked-hosts`,
`adblock-cache.dat`), are not part of the interface.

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
`url.default_page` and `url.start_pages` (`ermine://start`). Settings Ermine does not act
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
| `auth.cookies.persist_session` | list of URL patterns | `[]` |
| `auth.kerberos.server_allowlist` | list of hosts / wildcards | `[]` |
| `auth.kerberos.delegate_allowlist` | list of hosts / wildcards | `[]` |
| `auth.netrc.enabled` | bool | `true` |
| `auth.client_cert.select` | `ask`, `auto` or `never` | `ask` |
| `auth.client_cert.rules` | list of `{pattern, subject?, issuer?}` | `[]` |
| `auth.entra.enabled` | bool | `true` |
| `auth.entra.authorities` | list of hosts | the Entra authorities |

New settings may arrive in minor releases with defaults that keep the old behaviour.
`docs/SSO.md` describes the `auth.*` settings.

### Deprecated names

Renamed before the freeze; the old names still work until 1.0.0 removes them. In
`config.toml`/`autoconfig.toml` (dotted, nested or in `[[pattern]]`) they apply to the new
setting with a startup warning (`<old> is now <new>; update config.toml`); `:set` accepts
them with the same warning; RPC `config.get`/`config.set`/`config.unset` resolve them
silently. `:set` writes the new name to `autoconfig.toml`. The table is `DEPRECATED` in
`crates/ermine-core/src/config.rs`.

| Old name (removed in 1.0.0) | New name |
|---|---|
| `auth.netrc` | `auth.netrc.enabled` |
| `content.cookies.persist_session` | `auth.cookies.persist_session` |
| `tabs.tile.ratio` | `panes.ratio` |

Deprecated in RPC, removed in 1.0.0: a pane id where a tab id is expected (`id` of
`tab.close`, `tab.focus`, `js.eval`, `page.*`; `tab` of `pane.*`). Up to 0.28 a tab's id
was its focused pane's browser id; tabs have ids of their own since 0.29, and a pane id
still names the pane's tab for this one release cycle (an id that is both means the
tab). The replacement is the tab's `id` from `tab.list`, or `pane` for a page. The
fallback is `tab_in_window` in `crates/ermine-app/src/shell/rpc.rs`.

Retired with the pane model (0.26): `tabs.layout` and `tabs.tile.panes` meant "tile the
first N tabs", which no longer exists. They are accepted in `config.toml`, ignored, and warn
with a sentence about the new model; `:set` warns the same way; RPC `config.set` answers
with that sentence as an error. They are removed in 1.0.0. The table is `RETIRED` in
`crates/ermine-core/src/config.rs`.

## Commands

qutebrowser's command names, arguments and flags (`crates/ermine-core/src/commands.rs`,
generated from qutebrowser's documentation), `:later`, `;;` chaining, the `{url}`-style
variables (`{url}`, ...) and the default aliases. Ermine's own commands: `keys`,
`focus-input`, for bookmark folders `bookmark-move`, `bookmark-folder-rename`,
`bookmark-folder-del`, `bookmark-import` (`chrome`, `firefox-html`, `qutebrowser`) plus
`bookmark-add`'s `-f/--folder` and `-F/--ask-folder` (bound to `gM`), and the pane
commands. A tab has one or more panes (one web view each); commands that act on the
page act on the focused pane of the current tab, `tab-*` commands on whole tabs:

- `pane-new [URL]`, `pane-close [-f]`, `pane-focus [left|right|up|down|next|prev|master]`
  (count repeats), `pane-zoom`, `pane-layout tile|monocle|toggle`, `pane-promote`,
  `pane-ratio [N|+|-]`, `pane-masters [N|+|-]`, `pane-break`, `pane-move [INDEX|new]`
  (asks without an index), `pane-rename [NAME]`;
- `tab-merge [INDEX]` (asks without an index), `tab-rename [NAME]`;
- `open --pane` (`-P`) opens in a new pane of the current tab; the hint target `pane`
  (`;p`, `hint links pane`) opens a link's resolved URL the same way;
- `tab-select TAB.PANE` (`2.3`: the third pane of tab 2) focuses that pane and its tab,
  as the tab completion and `ermine://tabs` list them; a substring focuses the first pane
  whose title or URL contains it.

Deprecated, removed in 1.0.0: `tile-focus`, `tile-zoom`, `tile-ratio` and `tile-toggle` run
`pane-focus`, `pane-promote`, `pane-ratio` and `pane-layout toggle` with the same arguments
and warn (`<old> is now <new>; update your bindings (it goes away in 1.0.0)`); `tile-count`
does nothing but warn. The table is `DEPRECATED_COMMANDS` in `crates/ermine-core/src/config.rs`.

Sessions (`~/.ermine/sessions/*.toml`) keep panes: a tab with more than one pane (or a named
pane) adds `panes = [{url, title, name?}]`, `focused`, `layout`, `ratio` and `masters`; its
`url`/`title` stay the focused pane's, and a single-pane tab is written as before, so
sessions from older versions load as single-pane tabs.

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
  windows) and one or more panes; a pane's id is its browser id. A `tab` object's `url`,
  `title` and `loading` are its focused pane's, and methods that act on a page take
  `pane` and default to the tab's focused pane;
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
browser and lists, one per line, parse errors, deprecated and retired names (with what
replaces them), unknown settings, refused values, and bindings to unknown or deprecated
commands. It exits 0 when it lists nothing and 1 otherwise; the wording of the lines is
not promised.

| Variable | Effect |
|---|---|
| `ERMINE_DIR` | the home directory |
| `ERMINE_RPC_SOCKET` | the socket path (server and clients) |
| `ERMINE_FOREGROUND` | stay attached to the terminal, like `-f` |
| `ERMINE_NEW_INSTANCE` | start a new instance instead of handing the arguments over |

Not promised: `ERMINE_TEST_AUTH`, `ERMINE_TEST_CLIENT_CERT`,
`ERMINE_TEST_IGNORE_CERT_ERRORS`, `ERMINE_AUTH_SERVER_ALLOWLIST` (test knobs), and
`RUST_LOG` filters.

## Pages

These `ermine://` URLs exist (`qute://` is an alias): `start`, `bookmarks`, `tabs`,
`history`, `version`, `log`, `plainlog`, `settings`, `bindings`, `configdiff`, `help`,
`back`, `spawn-output`, `sso`. Their content and layout are not promised.

## Not promised

- The page scripts in `crates/ermine-app/src/js` and the globals they install.
- The `__ermine:` console-message protocol between page scripts and the browser.
- How Ermine uses DevTools and CEF internally.
- The log format (`ermine.log`, `ermine://log`) and statusbar wording.
- The egui chrome: how the tab bar, statusbar, completion and prompts look.
- `cache/` and the other private files named above.

## Breaking changes

Made only in a major release, never silently:

1. The major version goes up (`docs/RELEASING.md`).
2. The CHANGELOG section for that release has an `Upgrading` part that names every
   broken interface and says what to do (rename a setting, change a script).
3. An incompatible RPC change also bumps `PROTOCOL_VERSION`; a client compares it with
   `version`'s `protocol`.
