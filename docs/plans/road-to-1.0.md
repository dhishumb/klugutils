# Road to Ermine 1.0.0

Status: agreed 2026-10-28. Replaces the "Road to 1.0.0" section of
`~/.claude/plans/this-is-a-passion-sunny-flame.md` from v0.25.0 on. One release per phase,
shipped as soon as the phase passes its gates; no stopping between phases.

## Goal

Get Ermine to a 1.0.0 the user can live in all day. That means two things. First, fix what
the user hit on 2026-10-28 with 0.22: the plyterm keys were missing, `:config-edit` opened
nothing, and some help texts said "qutebrowser". Second, replace the tiling model with
plyterm's: a tab owns its own panes, tiling off zooms a pane, and a pane can be broken out
into its own tab. Then freeze the interfaces on that model and ship a signed 1.0.0.

The user's words: "a tab is a window and it can have tiles. a new tab is a tab and can have
its own panes. if i want to move a pane to its own tab that should be allowed."

## Phases

| Version | Phase | Contents |
|---|---|---|
| 0.23.0, 0.24.0 | already committed locally (9446a4f, 646dad9) | ⌘ keys on the old model, interface freeze draft, headless Linux CI. Push them first so CI runs on GitHub. |
| 0.25.0 | A: fixes from the first day with 0.22 | `config-edit` editor resolution and a clear error, `⌘,`; "Ermine" instead of "qutebrowser" in user-facing texts; the key-posting harness; local install |
| 0.26.0 | B: panes inside tabs | the plyterm model in ermine-core and the shell, plyterm's key table, sessions with panes, deprecated aliases for `tile-*` and `tabs.layout`/`tabs.tile.*` |
| 0.27.0 | C: panes everywhere else | RPC/SDK/`ermine-cli` pane fields, methods and events; `ermine://tabs`, tab completion and `:tab-select` list panes; hint target `pane`; `docs/INTERFACES.md` rewritten for the model; smoke test covers panes |
| 0.28.0 | D: should-haves | a which-key sheet for the `⌘p`/`⌘t` groups (plyterm's), `tabs.show`/`tabs.position`, an Arch `PKGBUILD`; multi-window relayout fix |
| 0.29.0 | E: release candidate | freeze audit against the code, every deprecated name warns, CHANGELOG `Upgrading` for 1.0, the user checklist below |
| 1.0.0 | F: 1.0 | deprecated names removed, signed install verified, no other behaviour change |

**Added 2026-10-28, from the user's day at work:** phase **A2, page interaction**, runs
alongside B in its own worktree. Its symptoms:
- Some links "say link not found".
- Once a page's menu opened, navigation and clicking stopped working, and `f` did nothing.
- A dropdown with a search box had no keyboard way into the box.

Version numbers are assigned in shipping order. Whichever of A2 and B is ready first takes
0.26.0, and every later phase moves up by one.

The order puts the small, painful fixes first (A) so the user gets them fast. The model change
(B) comes before anything that exposes panes (C), and the freeze is redone only once the model
exists (C, E).

## Design

### Shipping and installing

- **Every phase ends in a release** following `docs/RELEASING.md`: release commit, push,
  annotated tag, `gh release create`, `release.sh --upload` on macOS and on megabox. The user
  asked to "keep chugging", so the next phase starts right after.
- **Publishing may be blocked.** The auto-mode classifier refused `git push`/`gh release` on
  2026-10-28. If it refuses again, commit locally, build the Linux tarball on megabox and keep
  going. The pending publish commands are listed for the user, and the next phase does not wait.
- **The build is installed locally after each release**, so the user tests the newest Ermine and
  not the 0.21 left in `/Applications`. The command is
  `SKIP_BUILD=1 ./scripts/install.sh --upgrade`. It adds `ERMINE_SKIP_CODESIGN=1` unless the
  `ermine-codesign` identity already exists, because creating the identity asks for a password.
  The install only runs when no Ermine is running, since the installer refuses to swap a
  running bundle. If one is running, the install is reported as pending.

### Phase A: fixes from the first day

- **`config-edit` opened nothing.** qutebrowser's default `editor.command` is `gvim -f {file}`,
  which this Mac does not have. Ermine now resolves the editor as follows, while the setting is
  still at qutebrowser's default:
  1. `$VISUAL`, then `$EDITOR`. A Dock launch has neither, so they are read once at startup
     from the login shell on a thread: `$SHELL -lic 'printf "%s\n%s" "$VISUAL" "$EDITOR"'`.
  2. A GUI editor gets its wait flag: `code`/`zed`/`cursor` `--wait`, `subl`/`mate` `-w`,
     `gvim`/`mvim` `-f`.
  3. A terminal editor (`nvim`, `vim`, `hx`, `nano`, ...) runs inside a terminal found on the
     system. The order is the one in `$TERM_PROGRAM` if set, then `ghostty`, `kitty`, `wezterm`,
     `alacritty`, then plyterm's CLI if it has one. The builder verifies the exact argv for each
     terminal that is installed here, and drops any it cannot verify.
  4. Last resort: `open -W -n -t {file}` on macOS, `xdg-open {file}` on Linux.

  A launcher that returns at once (`open` without `-W`, a terminal that forks) would end the
  mtime watcher immediately. So when the process exits within 2 s, the watcher keeps polling
  the file until 30 minutes pass with no change. Saves still apply live.

  When nothing can be started, the statusbar says why and what to set, for example:
  `config-edit: no editor found (gvim missing, $EDITOR unset); set editor.command, e.g. ["zed", "--wait", "{file}"]`.
  The same resolution serves `edit-text` and `edit-url`. `⌘,` (Linux `Alt-,`) is bound to
  `config-edit`, the macOS preferences convention.
- **"qutebrowser" in user-facing texts.** Command and setting descriptions that mean the
  running app say "Ermine". Mentions that credit qutebrowser stay: the help page, and
  "qutebrowser's" in doc comments. `tools/gen-settings.py` applies the replacement, so
  regenerating keeps it. `commands.rs` has no generator any more and is edited directly. A
  core unit test keeps it that way: no command or setting description contains
  "qutebrowser" outside an explicit allowlist.
- **Key harness.** `cargo xtask keys --pid N '<Meta-d>' '<Meta-p>' 'b' ...` posts real key
  events to one process with `CGEventPostToPid`, through the `core-graphics`/`objc2` crates,
  so it stays in Rust. It needs neither focus nor the frontmost app, and the user's typing is
  never touched. On 2026-10-28 System Events keystrokes leaked into the user's terminal. If
  `CGEventPostToPid` does not reach a background app's key window, the harness activates Ermine
  itself, refuses to send while another app is frontmost, and aborts if focus changes. Every
  key test from now on uses it. CLAUDE.md's "verified: `<Meta-h>` does not hide the app" claim
  is re-verified with it or removed.

### Phase A2: menus, hints and links

The user's work sites are not reachable from here. Each symptom is therefore reproduced with
local test pages that copy what component libraries do, and with public sites that have the
same kind of menus (GitHub, MDN). The causes below are hypotheses until a page reproduces them.

- **Hint labels under the top layer.** Menus built with `<dialog>.showModal()` or the popover
  API live in the browser's top layer, where no z-index reaches. Portal menus (MUI, Radix,
  Atlassian) use z-indexes in the thousands. The hint labels go into a `popover="manual"`
  container shown with `showPopover()` after discovery, so they are the last top-layer
  element. Where the popover API is missing, they fall back to z-index 2147483647.
- **Hint discovery misses elements:**
  - It walks open shadow roots, recursively.
  - It includes qutebrowser's `all` selectors: the `role=` list, `[tabindex]:not([tabindex="-1"])`
    and `[contenteditable]`. Ermine should read `hints.selectors`, and the builder checks
    that it does.
  - It also includes elements with `cursor: pointer` that have no clickable ancestor, which
    is how vimium finds `div`s with click handlers.
  - When a modal `<dialog>` is open or the page uses `inert`, elements outside it are
    dropped: they cannot be clicked, so labelling them only hides the right ones.
  - Same-origin iframes are already walked. Cross-origin iframes go through DevTools
    (`Page.getFrameTree` plus `Runtime.evaluate` with each frame's execution context) if the
    builder finds that reliable. Otherwise it is a documented limitation.
- **Scrolling when a menu locks the page.** With `body { overflow: hidden }` window scrolling
  does nothing. `scroll`/`scroll-page`/`scroll-to-perc` scroll the nearest scrollable
  ancestor of the active element. Failing that, they scroll the largest visible scrollable
  element, as vimium does.
- **Reaching a search box in a dropdown.** `hint inputs` and `gi` (`hint inputs --first`) find
  inputs in shadow roots and the top layer. A new `focus-input` bound to `gI` focuses the
  first visible input of the topmost open dialog, popover or menu, else of the page, and
  enters insert mode. The builder checks qutebrowser has no conflicting `gI` default first.
- **"Link not found".** The builder reproduces it with a page of link kinds:
  - relative links, and links under `<base href>`;
  - `target=_blank` with and without `rel=noopener`;
  - `window.open()` that sets the location afterwards;
  - links whose `href` is `#`, `javascript:` or a pushState route;
  - links with percent-encoded or Unicode characters, or with spaces.

  Each is followed by mouse click, by `f`, and by `F`/`;b` (new tab). The URL that is loaded
  is compared with the one the link names. Likely suspects: `popup_requested` passing a popup
  URL through `fuzzy_url`, hint targets reading `getAttribute("href")` instead of the resolved
  `.href`, and `{hint-url}` losing encoding.
- **Clicks that do nothing.** A synthesized click must land on the element that
  `elementFromPoint` returns at the label's centre at click time, not at discovery time, because
  menus animate in. Hints re-read the rect before clicking and fall back to `el.click()` when the
  point is covered by another element.

### Phase A3: bookmark folders

The user asked for "a way to organize bookmarks. like have categories...basic organization".
The phase has to land before the 1.0 freeze, because the bookmark file is a promised
interface.

- **Folders, nothing more.** Each bookmark has one folder, a path like `Work/Jira`. The empty
  path is the top level. Tags are left out because the user asked for "basic organization".
- **Store.** `~/.ermine/bookmarks.toml` replaces `bookmarks/urls`, because qutebrowser's
  `url title` lines have no room for a folder. Each entry is
  `[[bookmark]] url, title, folder, added` (an RFC 3339 date). An empty `[[folder]]` entry
  keeps a folder that has no bookmarks yet. The file is written by temp file plus rename, as
  `bookmarks/urls` is today.
- **Migration.** When `bookmarks.toml` is missing, an existing `bookmarks/urls` is read into
  the top level. The old file is never modified or renamed. The user has no Ermine bookmarks
  yet, but other installs might.
- **Import.** `:bookmark-import chrome|firefox-html|qutebrowser [PATH]` keeps the source's
  folders:
  - Chrome's `Bookmarks` JSON, at the default profile path per platform when PATH is omitted.
    The user has 91 KB of Chrome bookmarks.
  - The Netscape bookmark HTML that every browser exports.
  - qutebrowser's `urls` file.

  Duplicates are skipped by URL, and the result says how many were imported, skipped and put
  in which folders.
- **Commands, keyboard first:**
  - `bookmark-add [URL] [TITLE] [-f/--folder F] [--toggle]`. When `-f` names a folder that
    does not exist, the folder is created.
  - `bookmark-move URL FOLDER`.
  - `bookmark-folder-rename OLD NEW`, which moves the subfolders too.
  - `bookmark-folder-del F`, which asks first when F is not empty and moves its bookmarks to
    the parent.
  - `M` stays qutebrowser's `bookmark-add`, to the top level.
  - A new binding (`gM`, unless taken) runs `bookmark-add` with a folder prompt. The prompt
    is a text prompt with completion of existing folders.
  - Completion for `bookmark-load`, `open` and the folder arguments shows `Folder › title`
    and matches folder names, so `:open jira` finds everything under `Work/Jira`.
- **`ermine://bookmarks` page.** Bookmarks are grouped by folder. Folders are collapsible
  (`<details>`, so the page stays plain HTML and hints work), with counts and a filter box
  that is hintable with `gi`. Each row offers move and delete through `ermine://` actions.
  The builder chooses the mechanism, preferring one that runs the same commands.
- **RPC.** `bookmark.list` returns `{url, title, folder}` and `bookmark.add` takes `folder`,
  both additive, so scripts can organize too. `docs/RPC.md` and `docs/INTERFACES.md` gain
  them, and the store file replaces `bookmarks/urls` in the layout section.

### Phase B: panes inside tabs

- **Model.** A window has tabs. A tab has one or more panes, and each pane is one CEF browser.
  The tab also holds its focused pane, its layout (`tile` or `monocle`), its master share and
  its master count. The browser fields of today's `Tab` (browser, id, title, url, loading,
  muted, closing, saved_mode, devtools, page_scripts) move to `Pane`. `pinned` and a tab name
  stay on `Tab`. This is plyterm's model, which is what the user asked for.
- **The list logic lives in ermine-core** as `ermine_core::panes`, with no CEF types. It is a
  `Tab<P>` holding the panes, the focus, the layout, the ratio and the masters. Its
  operations: add (stack or master), remove, focus by direction or next/prev, promote, break
  out, move to another tab, and `rects(area, gap)` for dwm with nmaster. It is generic over the
  pane payload, so every rule is unit-tested without a browser, the same way the keyparser is.
  `shell/tiles.rs` becomes a thin adapter.
- **What "current" means.** Every command that acts on "the current tab's page" (open, reload,
  scroll, hints, yank, zoom, JavaScript, find, caret, downloads, ...) acts on the focused pane
  of the current tab. `tab-*` commands act on whole tabs. `tab-close` closes every pane of the
  tab. Closing the last pane closes its tab. `open -t`, popups and `target=_blank` open a new
  tab with one pane, as now.
- **Tiling off does not scatter panes.** `pane-zoom` (`⌘z`) toggles monocle for the current tab:
  the focused pane fills the tab and the others are hidden. `pane-layout tile|monocle|toggle`
  (`⌘p t`) sets the layout explicitly. A new tab takes the `panes.layout` setting. In monocle
  the statusbar shows `pane 2/3`.
- **New panes.** `pane-new [URL]` (`⌘d`, `⌘p n`) opens a pane in the current tab at
  `url.default_page` or URL and focuses it. Its position follows `panes.new_position`: `stack`
  joins the bottom of the stack, plyterm's default; `master` takes the master. `⌘⇧p` and `⌘p s`
  do the same, since every non-master pane is in the stack under dwm. `open --pane URL` and
  the hint target `pane` (`;p`) open a link in a new pane.
- **Moving panes.** `pane-break` (`⌘p b`) moves the focused pane into a new tab right after the
  current one. `pane-move [INDEX]` (`⌘p m`) moves it into tab INDEX, at the bottom of its
  stack. With no INDEX it asks with a choice prompt listing the tabs and "new tab".
  `tab-merge INDEX` brings every pane of tab INDEX into the current tab, the inverse
  operation. A tab left with no panes closes.
- **Keys are plyterm's table**, `docs/USER_GUIDE.md` and `README.md` in `~/source/rust/plyterm`.
  On Linux every `⌘` chord becomes `Alt`, as in 0.23:

  | Keys | Command |
  |---|---|
  | `⌘d`, `⌘p n`, `⌘⇧p`, `⌘p s` | `pane-new` |
  | `⌘w`, `⌘p x` | `pane-close` |
  | `⌘h`/`⌘j`/`⌘k`/`⌘l`, `⌘⇧←↓↑→` | `pane-focus left/down/up/right` |
  | `⌘n` | `pane-focus next` |
  | `⌘←`/`⌘→` | `pane-ratio -`/`+` |
  | `⌘z`, `⌘p z` | `pane-zoom` |
  | `⌘⏎`, `⌘p p` | `pane-promote` |
  | `⌘p =`/`⌘p -` | `pane-masters +`/`-` |
  | `⌘p b`, `⌘p m` | `pane-break`, `pane-move` |
  | `⌘p t` | `pane-layout toggle` |
  | `⌘r` | `pane-rename` |
  | `⌘t n`, `⌘t x`, `⌘x` | `open -t` (default page), `tab-close` |
  | `⌘t h`/`⌘t l`, `⌘[`/`⌘]` | `tab-prev`/`tab-next` |
  | `⌘t 1`..`9`, `⌘1`..`⌘9` | `tab-focus N` (`9` = last) |
  | `⌘t r`, `⌘t H`/`⌘t L` | `tab-rename`, `tab-move -`/`+` |
  | `⌘?`, `⌘/` | `keys` |
  | `⌘:` | `cmd-set-text :` |
  | `⌘,` | `config-edit` (from phase A) |

  `⌘↑`/`⌘↓` stay unbound, since dwm has no per-row size. The `<Space>` chords from 0.20 to 0.23
  are rebound to the same commands (`<Space>t` becomes `pane-zoom`) or dropped where they no
  longer mean anything.

  Insert and passthrough modes get the same chords except the ones text fields need:
  `⌘x`/`⌘c`/`⌘v`/`⌘z`/`⌘a` and `⌘←→↑↓`. Without that the pane keys would be dead whenever a
  field has focus, which is most of the time on work sites.
- **Settings.** Ermine-only settings move to a namespace qutebrowser does not have, so a
  future upstream setting cannot collide with them (freeze finding #6 from 0.24):
  `panes.layout` (`tile`/`monocle`, default `tile`), `panes.ratio` (0.55),
  `panes.masters` (1) and `panes.new_position` (`stack`/`master`, default `stack`).
  `tabs.tile.ratio` becomes a deprecated alias of `panes.ratio`. `tabs.layout` and
  `tabs.tile.panes` meant "tile the first N tabs", which no longer exists. They are accepted,
  ignored, and warn with a sentence that explains the new model.
- **Commands.** `tile-focus`, `tile-zoom`, `tile-ratio` and `tile-toggle` become deprecated
  aliases of `pane-focus`, `pane-promote`, `pane-ratio` and `pane-layout toggle`. Using one
  shows the same kind of warning as the deprecated settings. `tile-count` warns
  "panes are opened with pane-new now". All of them are removed in 1.0.0. The command alias
  mechanism is the parser's existing `aliases` table plus a deprecation list in ermine-core,
  next to `config::DEPRECATED`.
- **Chrome.** A tab bar entry is the focused pane's title plus a pane count when there is more
  than one (`3: GitHub ·2`). Pane borders work as now, with the focused pane in blue. A click
  in a pane focuses it. `relayout` lays out the current tab's panes and hides every pane of
  every other tab.
- **Sessions.** Each `SessionTab` gains `panes: [{url, title}]`, `focused`, `layout`, `ratio`
  and `masters`, all `#[serde(default)]`. A session written by 0.25 or older, with only
  `url`/`title`, loads as a single-pane tab. Autosave and `_restart` keep panes.
- **Event routing.** CEF events carry `Browser::identifier()`. One lookup,
  `locate(id) -> (window, tab, pane)`, replaces "find the tab with this id" everywhere.
  `with_browser_window` stays as the entry point, so the multi-window swap rule in CLAUDE.md
  still holds.

### Phase C: panes in RPC, pages and completion

- **Tabs get their own ids.** Today a tab's RPC id is its browser's id. Tabs now get a counter
  id starting at 1, and panes keep the browser id. A `tab` object gains `panes: [{id, url,
  title, loading, focused}]` and `layout`. Its `url`/`title`/`loading` are the focused pane's,
  so single-pane scripts keep working.
- **Methods.** Those that take a tab (`js.eval`, `page.*`, `tab.close`, ...) also accept
  `pane`, and default to the tab's focused pane. New methods: `pane.list`, `pane.open {url?,
  tab?}`, `pane.close`, `pane.focus`, `pane.move {pane, tab|"new"}`, `pane.layout`.
- **Events.** New: `pane.opened`, `pane.closed`, `pane.focused`. The existing
  `tab.url`/`tab.title`/`tab.loading` gain `pane`. Everything is additive, so the protocol
  stays at 1, per the rule in `docs/INTERFACES.md`. The SDKs (Python, Node, Rust `Client`)
  and `ermine-cli` (`panes`, `pane-*`) follow.
- **Elsewhere.** `ermine://tabs`, the tab completion and `:tab-select` list panes indented
  under their tab. `docs/INTERFACES.md` is rewritten for tabs and panes. `tests/smoke.sh`
  gains checks for open, break, move, merge, zoom and close of panes over RPC.

### Phase D: should-haves

- **Which-key sheet**, plyterm's: after `⌘p` or `⌘t` with no second key for 400 ms, a panel
  lists the group's letters. It reuses the completion panel, the same way the choice prompt
  does.
- **Tab bar options**: `tabs.show` (`always`, `never`, `multiple`, `switching`) and
  `tabs.position` (`top`, `bottom`), qutebrowser's names and values.
- **Linux package**: `packaging/arch/PKGBUILD` that installs a release tarball, tested on
  megabox with `makepkg -si`.
- **Multi-window relayout**: `after_config_change` relays out every window, not only the
  active one. The 0.23 verification found the gap.

### Phase E and F: release candidate and 1.0.0

- **E (0.29.0)** audits `docs/INTERFACES.md` against the code by script: every setting name,
  command name, RPC method and event in the doc exists, and the reverse. Every deprecated name
  warns, the CHANGELOG has the 1.0 `Upgrading` text, and the user checklist below is
  published.
- **F (1.0.0)** removes the deprecated aliases and changes nothing else. The signed install
  path is verified: `install.sh` creates and uses `ermine-codesign`, `codesign -dv` shows it,
  and TCC grants survive an upgrade.
- **Gates for 1.0 that only the user can close**, listed in the 0.29.0 release notes:
  - Entra sign-in at work, read from `ermine://sso`.
  - One keyboard run of `install.sh`, which creates the signing identity with a password.
  - A day of real use on the pane model.
  - The new CI job green on GitHub, which needs the pushes.

## Files

- Phase A:
  - `crates/ermine-app/src/shell/spawn.rs` and `src/process.rs`: editor resolution and the
    watcher grace period.
  - `crates/ermine-app/src/main.rs`: the login-shell environment read.
  - `crates/ermine-core/src/{commands.rs,settings.rs,defaults.rs}` and `tools/gen-settings.py`.
  - `crates/xtask/src/main.rs` plus a `keys` module, and `crates/xtask/Cargo.toml`.
  - `CLAUDE.md`, `CHANGELOG.md`, `README.md`.
- Phase B:
  - New `crates/ermine-core/src/panes.rs`; `crates/ermine-core/src/{lib.rs,commands.rs,defaults.rs,settings.rs,config.rs}`
    and `tools/gen-settings.py`.
  - `crates/ermine-app/src/shell.rs` (`Tab`/`Pane`, routing, `relayout`, `open_tab`, close
    paths), `shell/tiles.rs` (rename to `shell/panes.rs`), `shell/windows.rs`, `shell/extra.rs`,
    `shell/hints.rs`, `shell/rpc.rs` (compile only).
  - `src/session.rs`, `src/ui.rs`.
  - Docs: `docs/INTERFACES.md`, `README.md`, `CHANGELOG.md`, `CLAUDE.md`.
- Phase C:
  - `crates/ermine-rpc/src/lib.rs`, `crates/ermine-app/src/shell/rpc.rs`,
    `crates/ermine-cli/src/main.rs`.
  - `sdks/python/ermine.py`, `sdks/node/{index.js,index.d.ts}`.
  - `docs/RPC.md`, `docs/INTERFACES.md`.
  - `crates/ermine-app/src/shell/pages.rs`, `crates/ermine-core/src/completion.rs`.
  - `tests/smoke.sh`, `examples/`.
- Phase D:
  - `crates/ermine-app/src/ui.rs`, `crates/ermine-core/src/{keyparser.rs,modeman.rs}` (the
    group timeout).
  - New `packaging/arch/PKGBUILD`.
  - `crates/ermine-app/src/shell.rs`.
- Phase E/F:
  - New `tools/check-interfaces.py` or an xtask subcommand.
  - `docs/INTERFACES.md`, `CHANGELOG.md`, `crates/ermine-core/src/config.rs` (alias removal),
    `scripts/install.sh`.

## Tests that must pass

Every phase:
- `cargo fmt --all --check`.
- `cargo clippy -p ermine-core --all-targets --locked -- -D warnings`.
- `cargo test -p ermine-core --locked`.
- `cargo xtask bundle` on macOS, with `ermine --version` printing the phase's version.
- `tests/smoke.sh` on megabox (`SMOKE_DISPLAY=:98`), plus `VK_DRIVER_FILES=/nonexistent
  tests/smoke.sh`.

Phase A:
- A unit test that no command or setting description says "qutebrowser" outside the allowlist.
- Editor resolution unit tests (pure function: env + which-lookup -> argv) for each branch.
- In the real app: `:config-edit` with `EDITOR=nvim` and `editor.command` at its default
  opens a terminal editor here. With `editor.command = ["false"]` it shows the error text. With
  a fake editor script that edits and exits, `config.toml` is re-sourced.
- The key harness drives `⌘?` and `<Meta-p>x` into a background Ermine, and the log shows the
  matches.

Phase B, `ermine_core::panes` unit tests:
- `rects` for 1..5 panes with masters 1 and 2 and ratios 0.3/0.55/0.8. No gaps or overlaps
  beyond `gap`, and the union is the area.
- Focus direction table: the 0.23 table, plus nmaster 2.
- Add stack and add master, remove focused (focus moves to the neighbour), promote from
  master and from stack.
- Break and move: the source tab loses the pane, the target gains it at the bottom of its
  stack, and an empty source reports "close me".
- Merge.

Phase B, real app on macOS through the key harness:
- Three panes in one tab by `⌘d ⌘d`.
- `⌘h/j/k/l` move focus. Checked with `ermine-cli tabs`/`panes` once C exists, and before
  that with `ermine-cli eval 'innerWidth'` per pane plus a screenshot.
- `⌘z` zooms (the focused pane's `innerWidth` equals the content width, the others hidden), and
  `⌘z` again restores.
- `⌘p b` breaks the focused pane into tab 2. `⌘p m 1` moves it back.
- `⌘w` on the last pane closes the tab. `⌘x` closes a tab with three panes.
- A session saved with panes restores them, and a 0.24 session file loads.
- In insert mode (a focused `<input>`), `⌘l` moves focus and `⌘x`/`⌘c`/`⌘v` still cut, copy
  and paste in the field.

Phase C: `tests/smoke.sh` pane checks. Python and Node SDK example scripts list panes.

Phase D: the which-key sheet appears after 400 ms and not for a fast chord (log). The tab bar
hides under `tabs.show = never`. `makepkg -si` on megabox installs, and `ermine --version` runs.

Phase E: the interface audit script reports zero differences.

## Measurement

- **Success** means the user's three complaints are gone:
  - A ⌘ chord from plyterm's table does in Ermine what it does in plyterm, shown by the key
    harness log plus screenshots.
  - `⌘,` opens the config in the user's editor.
  - Turning tiling off zooms instead of scattering panes into tabs.

  After that, 1.0.0 ships with an interface document that matches the code (the audit
  script) and a green CI on GitHub.
- **Noise to control:**
  - Fresh `ERMINE_DIR` per run, so no autoconfig or session leaks in.
  - Only offline `ermine://` pages for automated checks. example.com's text changes by itself
    (it now prints six languages).
  - The key harness posting to the pid, never System Events while the user types.
  - The same window size per run, so `innerWidth` comparisons hold.
  - No other Ermine on the same profile. Never pkill one; end runs with `:later N quit`.
  - On megabox, display `:98`, since `:99` is shared, and never two cargo jobs in one
    checkout.

## Builder brief

You implement one phase of `docs/plans/road-to-1.0.md` in `/Users/vgupta/source/rust/qute`
(Ermine, a Rust re-implementation of qutebrowser on CEF). Read `CLAUDE.md` completely first;
its hard-won rules are binding. Synchronous key routing, the no-`Shell`-borrow pump, closing
parented views, `with_browser_window` and never pkilling a test instance are the usual traps.
Then read this plan's Design and Tests for your phase, and the files it lists.

Work rules:
- Leave the work uncommitted. The main session reviews, commits and releases.
- Bump `[workspace.package].version` to the phase's version (`cargo update -w`; the README's
  three spots; `sdks/node/package.json`; `sdks/python/pyproject.toml`). Write the CHANGELOG
  section in the file's voice: a theme line, `### Upgrading`, then Added/Changed/Fixed, saying
  what was wrong, what changed and why.
- Use a fresh `ERMINE_DIR` under the scratchpad for every app run, launch by path, and end
  runs with `:later N quit`.
- Drive keys only with the key harness once phase A has built it. Before that, only with
  Ermine verified frontmost before every keystroke, and abort if the user takes focus.
- Megabox is reached with `ssh megabox`. Sync with
  `git ls-files -z | tar --null -T - -cf - | ssh megabox 'tar -C ~/ermine-ci -xf -'`, build
  there, and run `tests/smoke.sh` with `SMOKE_DISPLAY=:98`. Do not touch `~/ermine` (the
  release checkout) unless the brief says so.
- Do not run whole-file reformatting outside `cargo fmt --all` (the tree is fmt-clean since
  0.24.0).

Keep CLAUDE.md's layout and rules accurate for what you change, especially the tiles
paragraph in phase B. Report concisely:
- What changed, per design point.
- Gate results, with the test summary lines and the smoke PASS lines.
- Screenshots you looked at, and your verdict on each.
- Anything unverified or deviating from the plan, with the reason.
