# Coming from qutebrowser

Ermine is qutebrowser's interface on Chromium (CEF). Your hands already know it; your
config needs translating.

## The same

- Modes, the key parser, counts, `;;`, `{url}`-style variables.
- All of qutebrowser's commands, arguments and flags ([COMMANDS.md](reference/COMMANDS.md))
  and its default bindings ([KEYS.md](reference/KEYS.md)).
- All 354 setting names with their types, allowed values and defaults
  ([SETTINGS.md](reference/SETTINGS.md)). Only `url.start_pages` and `url.default_page`
  default to `ermine://start`.
- Hints, quickmarks, bookmarks, sessions, caret mode, marks, macros, downloads, prompts,
  greasemonkey, adblocking, `:spawn` and userscripts with the `QUTE_*` environment and FIFO.
- `qute://` pages answer as `ermine://` (`qute://help` works).

## Different

| qutebrowser | Ermine |
|---|---|
| `config.py` (Python) | `~/.ermine/config.toml` (TOML, [CONFIG.md](CONFIG.md)) |
| `autoconfig.yml` | `~/.ermine/autoconfig.toml` |
| XDG directories (`~/.config/qutebrowser`, `~/.local/share/qutebrowser`) | one directory, `~/.ermine/` (`ERMINE_DIR`) |
| QtWebEngine | Chromium through CEF; `backend` and the `qt.*` settings are accepted and ignored |
| macOS: Qt swaps Ctrl and ⌘ in bindings | no swap: `<Ctrl-x>` is Control, `<Meta-x>` is ⌘ |
| one page per tab | a tab holds tiled panes ([GUIDE.md](GUIDE.md#tabs-and-panes)) |
| flat bookmarks | bookmarks with folders (`gM`, `:bookmark-add -f`) in `bookmarks.toml` |
| IPC socket, `:spawn`/userscripts for scripting | the same, plus a JSON-RPC socket with Python, Node and Rust SDKs ([RPC.md](RPC.md)) |
| sessions in YAML | sessions in TOML, kept in the encrypted store (`~/.ermine/sessions/NAME.toml` is taken in) |
| `tabs.position` `left`/`right` | refused: the tab bar is top or bottom |
| `<Escape>` in normal and insert mode is only the binding | the binding runs, then the page gets the key too, so menus and dropdowns close as in Chrome; `<Ctrl-[>` leaves insert mode unseen |

Ermine also accepts every setting, but does not act on all of them; a setting that
describes QtWebEngine or a part of qutebrowser Ermine does not have is stored and
ignored.

## Translating config.py

| config.py | config.toml |
|---|---|
| `c.tabs.position = 'bottom'` | `"tabs.position" = "bottom"` |
| `c.url.searchengines = {'DEFAULT': '...{}'}` | `[url.searchengines]` then `DEFAULT = "...{}"` |
| `config.bind(',x', 'tab-close')` | `[bindings.normal]` then `",x" = "tab-close"` |
| `config.bind('<Ctrl-e>', 'edit-text', mode='insert')` | `[bindings.insert]` then `"<Ctrl-e>" = "edit-text"` |
| `config.unbind('d')` | `[bindings.normal]` then `"d" = "null"` |
| `config.set('content.images', False, '*://example.org/*')` | `[[pattern]]` with `match = "*://example.org/*"` and `"content.images" = false` |
| `c.aliases['gh'] = 'open -t https://github.com'` | `[aliases]` with all aliases you want, defaults included |
| `config.source('other.py')` | not available; keep one file |
| `config.load_autoconfig()` | always on |

Python logic (loops, conditionals) has no TOML form. Put it in an RPC script and start it
with `startup = ["python3 ~/.ermine/myconfig.py"]`; the Python SDK can set settings and bind
keys ([RPC.md](RPC.md)).

## Bringing your data

| What | How |
|---|---|
| quickmarks | copy `quickmarks` into `~/.ermine/`; the format is the same |
| bookmarks | `:bookmark-import qutebrowser` (reads `~/.qutebrowser/bookmarks/urls` or `~/.config/qutebrowser/bookmarks/urls`, or the path you give); a `~/.ermine/bookmarks/urls` is also read once if `bookmarks.toml` does not exist |
| history | copy qutebrowser's `history.sqlite` into `~/.ermine/` (same schema): the next start moves it into the encrypted store |
| userscripts | Ermine looks in `~/.ermine/userscripts/`, then qutebrowser's directories |
| greasemonkey | `~/.ermine/greasemonkey/`, then `~/.local/share/qutebrowser/greasemonkey/` |

## Not implemented

| What | Status |
|---|---|
| `:config-write-py`, `:process`, `:devtools-focus` and the `:debug-*` commands | known, hidden from completion, report "not implemented" |
| `:navigate prev`/`next` (`[[`, `]]`, `{{`, `}}`) | not implemented; `up`, `increment`, `decrement` work |
| `:tab-focus stack-next`/`stack-prev` | not implemented |
| `:prompt-fileselect-external` | not implemented |
| `:download --mhtml` | not supported with CEF |
| vertical tab bars | refused |

## Names removed in 1.0.0

Ermine 0.x had a tiling model of its own before panes. 1.0.0 removed its names; a config
that still uses one gets a warning that says what to write instead, and
`ermine --check-config` lists them.

| Removed | Use instead |
|---|---|
| `auth.netrc` | `auth.netrc.enabled` |
| `content.cookies.persist_session` | `auth.cookies.persist_session` |
| `tabs.tile.ratio` | `panes.ratio` |
| `tabs.layout` | `panes.layout`; `pane-zoom` shows one pane at a time |
| `tabs.tile.panes` | nothing: a tab has its own panes (`pane-new`) |
| `:tile-focus` | `:pane-focus` |
| `:tile-zoom` | `:pane-promote` |
| `:tile-ratio` | `:pane-ratio` |
| `:tile-toggle` | `:pane-layout toggle` |
| `:tile-count` | nothing: remove the binding; open panes with `:pane-new` |
