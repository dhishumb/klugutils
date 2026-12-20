# Ermine's interfaces

What Ermine keeps stable. These interfaces are frozen as of 1.0.0 and follow semantic
versioning as `docs/RELEASING.md` defines it: a minor release may add to them, only a
major release removes or renames something or changes what it means. Anything not listed
here, and everything under [Not promised](#not-promised), may change in any release.

Every change to this list is called out in `CHANGELOG.md`. `tools/check-interfaces.py`
(a release gate) checks this file and `docs/RPC.md` against the code in both directions.

## Home directory

`$ERMINE_DIR` when set, else `~/.klugutils/data/ermine/` whether or not it exists
(`$KLUG_HOME/data/ermine/` with `KLUG_HOME` set). Not XDG. Moving `~/.ermine` there
(`install.sh --migrate`) ended with klugutils tag `last-migrate`: `--migrate` now refuses,
and every install mode refuses, changing nothing, while `~/.ermine` is a real folder and the
new one is missing. Ermine never looks in `~/.ermine` to
find its folder: on a machine that has not migrated it starts on the new, empty folder and
logs one line naming `~/.ermine` (moving it: check out klugutils tag `last-migrate`, run
`./klug update` there, then come back to main). Where this document and the others say
`~/.ermine`, they mean this directory.

| Path | What | Written by Ermine |
|---|---|---|
| `config.toml` | the user's configuration (below) | never, but for a starter of commented-out examples when it is missing, and once (1.14.1) the starter's commented-out plugin section when it has none |
| `config.example.toml` | that starter as this version writes it, then every setting commented out at its default (generated from the settings table); never read | yes, at every start when it differs |
| `extras.toml` | the bundled `ermine-extras`' settings (`extras/README.md`) | once, every key commented out, when it is missing |
| `autoconfig.toml` | `:set` / `:bind` overrides, loaded after `config.toml` | yes |
| `store.db` | the encrypted store (2.0): browsing history in qutebrowser's tables and the sessions (below), SQLCipher 4 under a key in the Keychain / Secret Service; unreadable without it | yes |
| `db-key.age`, `db-key.age.recipient` | the store's key sealed to the recovery key, and the recipient it was sealed to (below) | yes, when a recovery key is set up |
| `store.db.before-import-<UTC stamp>` | the store `ermine store import` replaced, still encrypted | yes |
| `store.db.pre-<version>` | before a migration moves plain files into the store, what it moves (and the store's rows), encrypted with the store's key: renamed over `store.db` it is the store as that migration made it; the two newest are kept | yes, before a migration (2.0.0: the 1.x history and sessions) |
| `sessions/<name>.toml` | a session file (an older Ermine's, or one written by hand): moved into the store, then deleted, at the next start or session command; `_autosave` (`auto_save.session`), `_restart` (`:restart`) and `_upgrade` (`install.sh --upgrade`) are Ermine's names | never (since 2.0) |
| `quickmarks` | qutebrowser format: one `name url` per line | yes |
| `bookmarks.toml` | bookmarks with folders (below) | yes |
| `bookmarks/urls` | qutebrowser's format, read once into the top level while `bookmarks.toml` does not exist | never |
| `history.sqlite` | a plain history in qutebrowser's schema (Ermine before 2.0, or copied from qutebrowser): moved into the store at the next start, then deleted with its `-wal`/`-shm` | never (since 2.0) |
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

Ermine reads the files any earlier version wrote; since 2.0 it moves `history.sqlite`,
`sessions/*.toml` and `passwords-never` into the store and deletes them. The contents of
`cache/`, the store's tables beyond what this page names, and the files Ermine keeps in
the home directory for itself (`runtime/`, `blocked-hosts`, `adblock-cache.dat`,
`safety-lists.dat`, `config-offered`) are not part of the interface. Saved logins are not in the home directory at all: they live in the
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
| `extras.enabled` | bool (the bundled `ermine-extras`' `:jump`, `:pr`, `:term`; its process runs from their first use until 10 minutes idle) | `true` |
| `chromium.components.enabled` | bool (Chromium's component updater: Widevine, CRLSet and others from `update.googleapis.com`; since 2.0.0) | `false` |
| `chromium.update_check.enabled` | bool (once a day, ask Google's version history API whether Chrome stable is ahead of Ermine's Chromium; off by default since 2.0.0) | `false` |
| `content.retention.forget_after` | int, minutes (a site's cookies, storage and history are forgotten this long after its last page closed; `0` never) | `0` |
| `content.retention.keep` | list of domains (each with its subdomains, never forgotten) | `[]` |
| `content.safety.lists` | list of block list URLs (https, or local files): phishing and malware sites stopped by a warning page | malware-filter's phishing and online URLhaus lists |
| `content.safety.lookalike` | bool, per-site (warn before a domain that imitates a well-known or often visited one) | `true` |
| `content.safety.signin` | bool, per-site (warn on a page dressed as Microsoft's sign-in on a host that is not Microsoft's) | `true` |
| `content.safety.signin_hosts` | list of domains (the organisation's own sign-in hosts, never warned about) | `[]` |
| `content.safety.clipboard` | bool, per-site (clipboard writes only with user activation; a command copied for the Run box or a terminal is taken back with a warning) | `true` |
| `content.safety.allow` | list of domains (each with its subdomains, no warning stops them) | `[]` |
| `window.fullscreen` | bool (every window opens fullscreen) | `false` |
| `window.single` | bool (one window: what would open another opens a tab; a multi-window session restores into it; on by default since 3.0.0) | `true` |
| `passwords.save` | bool, per-site (offer to save a login after a sign-in; the password goes into the OS secret store) | `true` |
| `colors.theme` | `ermine`, `light`, `catppuccin-mocha`, `catppuccin-latte`, `gruvbox-dark`, `gruvbox-light`, `nord` or `tokyo-night` (the chrome's and the `ermine://` pages' colours; `colors.*` values you set win) | `ermine` |
| `downloads.bar.keep_finished` | int, milliseconds (since 3.17; how long a finished download's row stays in the downloads bar; a failed or canceled one three times as long; `0` leaves at once) | `4000` |

New settings may arrive in minor releases with defaults that keep the old behaviour.
`docs/SSO.md` describes the `auth.*` settings. The setting names 1.0.0 removed are listed
under [Removed in 1.0.0](#removed-in-100).

## Commands

qutebrowser's command names, arguments and flags (`crates/ermine-core/src/commands.rs`,
generated from qutebrowser's documentation), `:later`, `;;` chaining, the `{url}`-style
variables (`{url}`, ...) and the default aliases. Ermine's own commands: `keys`,
`focus-input`, `frame-focus [next|prev|main]` (since 1.15.0; `]f`, `[f`, `gF`),
`link-select [next|prev]` (count repeats) and `link-follow` (unreleased; `<Shift-Down>`,
`<Shift-Up>`, `<Shift-Right>`, with `<Shift-Left>` bound to `back`), for
bookmark folders `bookmark-move` (asks for the folder when none is given),
`bookmark-folder-new`, `bookmark-folder-rename`, `bookmark-folder-del`,
`bookmark-import` (`chrome`, `firefox-html`, `qutebrowser`), the bookmark picker
`bookmark-jump` (since 1.18; `<Space>b`; `-t`, `-b`, `-w` as for `bookmark-load`) and `bookmark-key [-u/--url URL] [KEY]`
plus
`bookmark-add`'s `-f/--folder` and `-F/--ask-folder` (bound to `gM`), and the pane
commands. A tab has one or more panes (one web view each); commands that act on the
page act on the focused pane of the current tab, `tab-*` commands on whole tabs:

- `pane-new [URL]`, `pane-close [-f]`, `pane-focus [left|right|up|down|next|prev|master]`
  (count repeats), `pane-zoom`, `pane-fullscreen` (since 3.3; `<Meta-p>f`, `<Space>f`),
  `pane-layout tile|monocle|toggle`, `pane-promote`,
  `pane-ratio [N|+|-]`, `pane-masters [N|+|-]` (since 3.4 `+` stops while one pane is
  left for the stack), `pane-reset` (since 3.4; `<Meta-p>0`, `<Space>0`), `pane-break`, `pane-move [INDEX|new]`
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
  whose title or URL contains it. Since 3.13 `tab-select name:LABEL` picks a tab by its
  name (`tab-rename`) only: the exact name, else the one name that equals it in any
  case, starts with it or contains it (in that order; names that match equally well are
  an error that lists them); a plain argument tries the names that way before titles
  and URLs, and `tab-focus` takes a name (with or without `name:`) where it takes no
  index. `gn` opens `:tab-select name:`, whose completion lists named tabs first;
- `window-top-toggle` (since 3.13; `xx`) hides the title bar and the tab bar of every
  window together and shows them again, for the running Ermine only (`tabs.show` as a
  `:set -t` value, put back as it was); since 3.13 `window.hide_decoration` applies to
  open windows when it changes;
- `download-bar-toggle [-h/--hide]` (since 3.17; `xd`, and the last command of normal
  mode's `<Escape>`): hides the downloads bar while downloads still run (they go on, and
  the statusbar counts them), or on a hidden bar shows the running rows again; `--hide`
  only hides. The bar comes back for a new download or a failure.

Sessions live in the store since 2.0, each kept as the TOML document a session file holds;
a `sessions/<name>.toml` in that format is taken in. They keep panes: a tab with more than one pane (or a named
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
  `page.*`, `js.*`, `prompt.*`, `message.*`, `config.*`, `instance.*`, `bookmark.*`,
  `search.*` (since 3.9), and the plural `keys.*` and `events.*`), `version` and `quit`;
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
`ask`, `events`, `call`, `version`, `socket`; since 3.13 `focus` also takes a tab's name
as name:LABEL), `-s/--socket`, `--json` (the raw result), `--timeout` SECS (since 3.13; by default `eval`, `text`,
`html` and `selection` wait 20 s, `ask`, `events` and `call` for ever, the rest 60 s)
and the exit status (0, 1 the browser reported an error, a page that did not answer in
time included, 2 usage or connection error, or Ermine not answering in time).
The human-readable output is for people; scripts use `--json`.

## Command line and environment

```
ermine [-f|--foreground] [URL...] [:command ...]
ermine --hidden
ermine -V|--version
ermine --check-config
ermine keys [--json|--tsv] [QUERY...]
ermine -h|--help
ermine store status [--json]
ermine store export FILE [--json]
ermine store import FILE [--replace] [--json]
ermine store seal [--check] [--json]
ermine store recover [--json]
ermine store unlock [--json]
```

URLs open in tabs in order, `:command` arguments run once the first tab exists; while an
Ermine runs on the same home directory, the arguments go to it (`instance.open`).

`ermine --hidden` (3.10) starts the browser without showing it, for RPC clients (Pluck's
text search with Ermine closed): its window is not shown (macOS: an accessory app, no Dock
icon, never activated; X11: never mapped), no tab opens, no session is restored or saved,
and it serves RPC as a shown Ermine does. `version` says `"hidden": true` and lists the
feature `hidden-start`. The first request for its UI shows it: RPC `instance.open` (a
second `ermine [URL]`), `tab.open` and `pane.open` (`ermine-cli open`, `pane-open`),
`window.raise`, `tab.focus`, `pane.focus`, `prompt.ask` and `command.run` (any command
but `quit` and its aliases, which end it), and on macOS the reopen event (Dock, Finder,
`open -a`) and the open events (a link or a file from another app). It then becomes a
regular app, its window shows and takes the focus, and it does what a start does
(`_autosave` restored, else the start page; the startup scripts), with what the request
opens after that as in a running Ermine; from then on it is a normal Ermine. Never shown,
it quits by itself 5 minutes after its last RPC request (or after its last search ended),
as `:quit` does. Started while an Ermine runs on the same home directory, it exits 0 and
leaves that one as it is. An Ermine before 3.10 takes `--hidden` for no URL and starts as
`ermine` does.

`ermine --check-config` reads `config.toml` and `autoconfig.toml` without starting the
browser and lists, one per line, parse errors, names removed in 1.0.0 (with what
replaces them), unknown settings, refused values, and bindings to unknown or removed
commands. It exits 0 when it lists nothing and 1 otherwise; the wording of the lines is
not promised.

`ermine keys` (3.16) prints every key binding in effect (the defaults with the bindings
of `config.toml` and `autoconfig.toml`, as `:keys` lists them) without starting the
browser; it creates and writes nothing and touches neither the profile nor the store.
Words after it keep the rows that contain every one. `--json` is one object, `{"schema":
1, "product": "ermine", "keys": [{"keys", "what", "topic", "section"}, ...]}`, and `--tsv`
the same rows under a `keys what topic section` header (the klugutils help export, shared
with Ply and Pluck); the schema number, the field names and the section values (`type`,
`shared`, `product`) are promised, the topic names and the words in `what` are not. Plain
output is for people. Exit 0, or 2 for a usage error.

`ermine store` (2.0) manages the encrypted store without starting the browser, with the
contract the other dhishumb tools share (Kludge's `db` verbs). Exit 0 done, 1 failed (one
line on stderr, `ermine: ...`), 2 usage. A passphrase or the recovery secret is read from
the terminal with echo off (an export asks twice), or as one line of stdin when stdin is
not a terminal; never from arguments or the environment; under 12 characters exits 2,
`ermine: the passphrase needs at least 12 characters`. The lines and JSON below are
promised; `status`'s text is for people.

- `export FILE`: the store under the passphrase (SQLCipher's passphrase KDF), `0600`,
  written next to `FILE` and renamed; works while Ermine runs. `exported: FILE (N tables,
  M rows)`; `--json` `{"file","tables","rows"}`. An existing `FILE`: `ermine: store
  export: FILE already exists`.
- `import FILE [--replace]`: refused while an Ermine runs on the home directory (`ermine:
  store import needs Ermine stopped; run: ermine-cli :quit`). A wrong passphrase or a
  file that is no export: `ermine: store import: wrong passphrase or not an ermine
  export`, the store untouched. A store with data: `ermine: store import: the store
  already has data; use --replace (the current store is kept as PATH)`; with `--replace`
  it is kept as `store.db.before-import-<UTC stamp>`, as is, without `--replace`, a store
  this Mac cannot open. `imported: FILE (N tables, M rows)`; `--json`
  `{"file","tables","rows","backup"}` (`backup` a path or `null`).
- `seal [--check]`: the recovery status, `recovery: sealed to R` | `recovery: sealed to an
  old recipient (OLD); current is R` | `recovery: not sealed yet; current is R` |
  `recovery: not sealed (no recovery.pub)`; `--json` `{"recovery": "sealed"|"stale"|
  "none", "recipient", "sealed_to", "blob"}`. Without `--check` it seals first; with no
  recovery key: `ermine: store seal: no recovery key (put its public half in
  ~/.config/dhishumb/recovery.pub)`.
- `recover`: refused while Ermine runs (`ermine: store recover needs Ermine stopped; run:
  ermine-cli :quit`); reads the age secret (`AGE-SECRET-KEY-1...`), opens `db-key.age`,
  proves the key opens the store and puts it in this Mac's Keychain: `recovered: the
  store key is in this Mac's Keychain (account A)`, or `recovered: nothing to do, this
  Mac's Keychain key already opens the store`; `--json` `{"account","changed"}`. Errors:
  `ermine: store recover: no sealed key at PATH`, `... that secret does not open
  db-key.age`, `... the sealed key does not open this store` (exit 1), `... not an age
  secret key (AGE-SECRET-KEY-1...)` (exit 2).
- `unlock`: reads the key in the foreground, where the Keychain may ask once for a new
  build, makes it when there is no key and no store, tries the migration of plain files
  on an encrypted copy, and, unless an Ermine runs on the home directory, does what a
  start does (a backup, the plain history and session files moved in). On macOS it then
  reads Chromium's cookie key once, when Chromium made one (it never makes it). Lines:
  `unlocked: this build reads the store key (account A)`, then `dry run: nothing to move
  into store.db` or `dry run: WHAT -> store.db, checked on an encrypted copy` (`WHAT` like
  `history.sqlite (N visits, M pages), K sessions, passwords-never`) followed by `moved:
  WHAT into store.db (kept before as store.db.pre-VERSION)` or `moved at Ermine's next
  start (Ermine runs now)`, and on macOS `cookies: this build reads Chromium's cookie key
  too (account C)` or `cookies: no cookie key yet; Chromium makes it at its first start
  (account C)`; a cookie key it cannot read adds `ermine: Chromium's cookie key could not
  be read (...); ...` on stderr and still exits 0. `--json` `{"account","changed",
  "running","migration","moved","cookies","cookies_account","cookies_error"}`
  (`migration` `null` or `{"history_visits","history_pages","sessions","files",
  "store_rows"}`, `cookies` `read`|`none`|`skipped`|`error`). A migration that fails on
  the copy exits 1: `ermine: store unlock: the migration failed on a copy: ...`. Run headless (neither stdin nor stderr a terminal), the other verbs never show a
  Keychain dialog: `ermine: this build cannot read the store key without a prompt
  (account A); run in a terminal: ermine store unlock`.
- A store this Mac's keyring cannot open says (here, in the log and in the statusbar)
  `the store is encrypted but this Mac's Keychain has no key for it (account A); restore
  it with: ermine store recover, or ermine store import <export>` or `this Mac's Keychain
  key does not open the store (account A); restore it with: ...`; it is never replaced by
  a new key or a plain-text store. On Linux the keyring is the Secret Service.

The key is a Keychain generic password, service `dev.dhishumb.ermine`, account `db-key`
for the user's own directory and `db-key-<12 hex of sha256 of the directory's canonical
path>` for any other home directory. The user's own is `~/.ermine` or
`~/.klugutils/data/ermine` under the home the password database gives (not `$HOME`), found
with neither `ERMINE_DIR` nor `KLUG_HOME` set: since 3.5.0 a directory named through
`ERMINE_DIR` has the hashed account, `ERMINE_DIR=~/.ermine` included. `KLUG_HOME` (the klugutils root in
place of `~/.klugutils`) is read by the shared `klug-paths` crate, for scratch runs. Chromium's cookie key (macOS) is the same service's account `cookies`,
or `cookies-<the same 12 hex>`. The recovery recipient is read from `$DHISHUMB_RECOVERY_PUB`, else
`~/.klugutils/recovery.pub` (`klug migrate` copied the old `~/.config/dhishumb/recovery.pub`
there).

| Variable | Effect |
|---|---|
| `ERMINE_DIR` | the home directory (a scratch one: its store key is never the `db-key` account) |
| `ERMINE_RPC_SOCKET` | the socket path (server and clients) |
| `ERMINE_FOREGROUND` | stay attached to the terminal, like `-f` |
| `ERMINE_NEW_INSTANCE` | start a new instance instead of handing the arguments over |
| `DHISHUMB_RECOVERY_PUB` | the recovery key's public half (`age1...`), in place of `~/.klugutils/recovery.pub` and `~/.config/dhishumb/recovery.pub` |

Not promised: `ERMINE_TEST_AUTH`, `ERMINE_TEST_CLIENT_CERT`,
`ERMINE_TEST_IGNORE_CERT_ERRORS`, `ERMINE_TEST_ENTRA_AUTHORITY`, `ERMINE_AUTH_SERVER_ALLOWLIST`,
`ERMINE_CHROMIUM_CHECK_URL`, `ERMINE_CHROMIUM_CHECK_NOW`, `ERMINE_TEST_RETENTION_SECONDS`, `ERMINE_TEST_BACKGROUND`,
`ERMINE_TEST_PASSWORD_STORE` (a plain-text password store, tests only),
`ERMINE_TEST_KEYCHAIN` (a throwaway keychain file instead of the default one, macOS tests;
never for `~/.ermine`'s store key), `ERMINE_TEST_KEY` (a fixed store key for scratch home
directories, debug builds only), `ERMINE_TEST_MOCK_KEYCHAIN` (Chromium's mock cookie key
instead of a login Keychain item on macOS, its fixed key instead of a Secret Service item
on Linux since 3.6.0; `ERMINE_TEST_BACKGROUND` implies it),
`ERMINE_EXTRAS_IDLE_SECS` (seconds before the bundled `ermine-extras` exits unused),
`ERMINE_HIDDEN_IDLE_SECS` (seconds before an `ermine --hidden` never shown quits; 300 by
default), `ERMINE_TEST_SERP_DUMP` (a directory where each reading of `search.results`'
hidden page also saves its DOM as `serp-<id>.html`, to make extractor fixtures from real
pages; debug builds only), `ERMINE_TEST_SERP_SIZE` (`WxH`, that hidden page's size instead
of the window's, to see the page a user's window size gets; debug builds only),
`ERMINE_TEST_DROP_CEF_WORK` (milliseconds after Chromium is ready from which CEF's pump
requests are dropped, the stall test's fault; debug builds only), `ERMINE_TEST_NO_RESCUE`
(`1`: the pump watch only probes and reports, no safety pumps; debug builds only),
`ERMINE_TEST_INVISIBLE` (`1`: windows are created and never shown) (test
knobs), `ERMINE_KEY_FD` (the pipe a relaunched Ermine gets its store key on, set by
Ermine itself for the process it starts),
`ERMINE_BENCH_LISTS` (a benchmark's input), `ERMINE_STARTUP_TIMEOUT` (Linux: seconds the
start may take before its watchdog ends it, `0` = off), and `RUST_LOG` filters.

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
