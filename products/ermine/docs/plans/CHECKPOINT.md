# Checkpoint

Plan: `docs/plans/road-to-1.0.md` (done). Now: 1.1.0, driven by the user's feedback.

## State (2026-11-05)

- **3.5.0** (2026-11-21, built in klugutils, wave 2 of docs/plans/klug-migrate.md):
  Ermine's folder is `ermine_rpc::ermine_dir` (`ERMINE_DIR`, else
  `~/.klugutils/data/ermine` once it exists, else `~/.ermine`), the Keychain accounts are
  `klug_paths::key_account` (a folder named through `ERMINE_DIR` is never the real one, so
  `install.sh` no longer exports it), `install.sh` has `--migrate`, `SIGN_IDENTITY`,
  `APP_DIR` and `KLUG_SCRATCH`; `tests/migrate-scratch.sh` needs a debug bundle.
  Development is in `klugutils/products/ermine` from here; `dhishumb/ermine` is frozen
  at v3.4.2.
- **3.4.2** (2026-11-20): the `proc-macro-error2` future-incompat notice is hidden
  (`.cargo/config.toml`), by the user's choice. `age` stays on 0.11: 0.12.1 requires
  `p256` -> `crypto-bigint` 0.5.5 (RUSTSEC-2026-0387), tried and reverted. When that is
  fixed: bump `age`, remove the config section, and the fixture test
  `a_seal_made_with_age_0_11_still_opens` must stay green; also re-open a store and
  `db-key.age` made by an older build with the real binary (scratch dir, `ERMINE_TEST_KEY`).
- **3.4.1** (2026-11-19): manifest hygiene for Cargo 1.100's default lints (unused
  `authors`/`repository` in `[workspace.package]`, unused `tokio` workspace dependency).
  No behaviour change. The `proc-macro-error2` future-incompat notice (via `age` 0.11)
  stays until `age` is bumped.
- **3.4.0** (2026-11-18): the user lost two side-by-side panes to a top/bottom pair and
  could not get back (inferred: `<Space>i`, masters 2 of 2). They said yes to all three:
  layout messages name the way back (`way_back` = `first_key` or the command),
  `:pane-reset` (`⌘p 0`, `<Space>0`), and `pane-masters +` keeps one stack pane
  (`Tab::masters_step` returns whether it changed). megabox now has two 1440p monitors on
  HDMI (`~/.local/bin/monitors` rewritten 2026-11-16), dwm under ly, X auth
  `/run/user/1000/lyxauth`.

- **3.3.0** (2026-11-14): `:pane-fullscreen` (`⌘p f`, `<Space>f`), asked for through the
  Pluck session before the move into the klugutils monorepo. State is `ChromeState::pane_fs`
  (per window); `chrome.rs` has toggle/leave/check (`sync_chrome` ends it when its tab is
  not current or not monocle) and the statusbar rule (shown only for command line, prompt,
  message; decided before each frame). `fullscreen --leave` under it asks the page first.
  Not run on macOS (a test instance going fullscreen would take the user's screen); the
  smoke test covers it on megabox. A session saved while on stores monocle.

- **3.2.0** (2026-11-13): extras' `:prs` renamed `:pr` (the user, through the Pluck
  session: ":pr please"); no alias kept, since a hidden command would need a new RPC
  field. The same thread's "lost pane close key" was a misremembered key: `⌘p x` and `⌘w`
  both close a pane in 3.1.0 (key harness, background instance), `<Space>px` never
  existed, and `<Space>p` is `:pr`.

- **3.1.0** (2026-11-12): the user found arrow-key scrolling choppy next to Chrome (at
  work, Google's AI view). Measured: frame rate fine (120-137 fps on the 144 Hz display),
  but `scrolling.smooth` off made each `<Down>` a 40 px jump in one frame. Default is now
  on (`OVERRIDES` in gen-settings.py). `j`/`k` still jump (the user uses arrows; animate
  them if asked). Also rusqlite 0.42 / SQLCipher 4.20 for RUSTSEC-2026-0502; old and new
  open each other's stores (8/8). One earlier run reported "key does not open the store"
  going from the 3.0.0 debug bundle to the new one and was not reproduced; its message is
  the key-mismatch one. megabox 233/233 vk+gl. perf.py not run.

- **3.0.0** (2026-11-11): the user, directly: "i want ermine to always just have one
  window. if that is a setting that should be on by default" and "private or odinary
  should be inherited from where they start". `window.single` defaults to true (a frozen
  interface changes meaning, hence the major). `open_tab` and `open_window_here` take the
  current tab's privacy (typed `open -t`/`-b`/`-w`, `help -t`, marks, download view);
  what starts outside a tab passes None (`instance.open`, RPC `tab.open`, sessions,
  `:undo`). RPC unchanged, protocol 1. Open: from a private tab there is no command for
  an ordinary tab (switch tabs, or `ermine-cli open URL`); `ermine://tabs` and the
  `:tab-select` completion still do not mark private tabs. perf.py not run.

- **2.2.0 published** (2026-11-11): private tabs instead of private windows and
  `window.single`, asked for through the Pluck session (pluck-a2; Pluck 3.23.0 gates on
  `version.features` `private-tabs`). A private pane holds an `Rc<Private>` (request
  context + fingerprint key, `panes.rs`), shared by its tab's panes, popups and
  link-opened tabs; no window-level private flag is left. `window.single` (default
  false: `-w` opening a window is a frozen interface; the user turns it on) adopts
  pending windows as tabs (`windows.rs` `adopt_window`) and merges session windows in
  `load_session_tabs`. `ermine-cli open [URL] --private`, `window.list.private_tabs`
  (install.sh counts with it). megabox 231/231 vk+gl. Not measured with perf.py (no
  hot path changed; macOS perf needs a throwaway keychain and takes the focus). Open:
  `ermine://tabs` and the `:tab-select` completion do not mark private tabs; a typed
  `:open -t` from a private tab is an ordinary tab (documented, the user may want it
  the other way). Install pending (user runs install.sh).

- **2.1.1 published** (2026-11-11, v2.1.1 = 570882b): CEF 156.0.26 / Chromium
  156.0.8078.88 (`cef` 156.4.0), on its own before 2.2.0 as RELEASING.md asks. CEF
  156.0.28 (same Chromium) has no `cef` crate yet. megabox 221/221 vk+gl.

- **2.1.0 published** (2026-11-09, v2.1.0 = d7abb6e): `ermine-extras` on demand
  (`ermine_core::ondemand`, `shell/ondemand.rs`, bundle manifest `ermine-extras.json`
  from `ermine-extras --manifest`; idle exit 10 min, `ERMINE_EXTRAS_IDLE_SECS`). Helpers
  watch their browser (`qos.rs`, `DISPATCH_PROC_EXIT`, `ORPHAN_GRACE` 10 s). install.sh
  waits for all old-bundle processes and `sweep_orphans` stops `--type=` orphans of the
  replaced bundle (`tests/install-sweep.sh`). Bookmarks page states the `<Space>b` leader.
  User's stray "ermine Helper 18070": likely a network service stranded by the teardown
  watchdog (unconfirmed; asked the user for `ps -o pid,ppid,lstart,command -p PID`).
  megabox 221/221 vk+gl. Shared CEF_PATH is now `~/Library/Caches/ermine-cef`.
  Install pending (user runs install.sh).

- **2.0.2 published** (2026-11-06, v2.0.2 = d7a1674): `<Escape>` closes Jenkins's tippy.js
  dropdowns, which have no Escape handling in any browser (the Escape already reached the
  page, trusted, in normal mode). CEF `on_key_event` (key the page left unhandled) after an
  Escape `escape_reaches_page` let through runs `js/dismiss.js`: a synthetic press on
  `<body>` when a visible `aria-expanded="true"` control exists. Fixtures
  `tools/testpages/jenkins-{dropdown,dialog}.html` run Jenkins's own code (vendored, MIT).
  Open: popups in iframes/shadow roots not covered; a page acting on body clicks sees one
  on an unhandled Escape while something is expanded. megabox 215/215 vk+gl. Install
  pending (user runs install.sh; supersedes 2.0.1).

- **2.0.1 published** (2026-11-05, v2.0.1 = faf5e63): `frame-focus` moves take turns
  (`framemap::FocusMoves`); fixed the cross-site frame smoke flake (5/20 -> 0/20). megabox
  212/212 vk+gl. Install pending: the user runs `ERMINE_BUNDLE=dist/ermine-2.0.1-... 
  scripts/install.sh --upgrade` (codesign identity + Keychain dialogs).

- **2.0.0 published** (2026-11-05, v2.0.0 = 5d6a57a): Pluck's security pass
  (`~/source/rust/clippro/pluck/docs/plans/security-brief-ermine.md`). `store.rs`: history,
  sessions and the never-list in SQLCipher `store.db`, key in the login keychain
  (`dev.dhishumb.ermine`/`db-key`), `ermine store status|export|import|seal|recover|unlock`;
  real cookie key (`cookies`); Chromium background services off; umask 077 + modes; log
  redaction and 1 h retention; `scripts/audit.sh` gate; install.sh signs with
  `ermine-codesign` (`-T /usr/bin/codesign` only), proves the key before the swap, rolls
  back. Test instances need `ERMINE_TEST_BACKGROUND=1` + `ERMINE_TEST_KEYCHAIN` (temp) or a
  debug `ERMINE_TEST_KEY`; `$S/livecheck2.sh` is the 2.x live check. Install pending: the
  user runs it (codesign identity + Keychain dialogs). Reported to pluck-a3. Known flake:
  cross-site frame follow/gI smoke checks (builder `frame-flake`).

- **1.18.2 published and installed** (2026-11-05, v1.18.2 = 5037fc0): spawned processes
  reaped at exit (`start_detached` on a thread; `read_lines` polls a pidfd / kqueue
  `NOTE_EXIT`; secret-tool error path). Linux clippy `-D warnings` now passes too (xtask
  keys tables, entra stub). megabox 205/205 vk; gl 204 then 205 on rerun (`gI` in a
  cross-site frame flaked once).

- **1.18.1 published and installed** (2026-11-05, v1.18.1 = f35cb49): quits on a busy Mac
  hit Chromium 156's 10 s teardown watchdog (exit 2; starved background-QoS workers and
  network service). `qos.rs`: `quitting()` overrides browser threads to user-initiated and
  SIGUSR2s `ermine Helper…` children; `boost_on_signal()` first in `ermine_helper.rs`.
  Hot swap under load 46-50 ms, exit 0. megabox 205/205 vk+gl.

- **1.18.0 published and installed** (2026-11-04, v1.18.0 = 32bc6f2): bookmark picker
  `<Space>b` = `:bookmark-jump [-t|-b|-w]` (`ermine_core::bookmark_jump`, `PromptKind::Jump`
  in prompt mode, keys in `chrome_key`), `:bookmark-key`, `key` in bookmarks.toml (written
  only when set) and RPC. megabox 205/205 vk+gl.

- **1.17.0 published and installed** (2026-11-04, v1.17.0 = c7038d9): Ermine's page JS in
  the isolated world `ermine` (`shell/world.rs`: `Doc {session, frame}`, `world_eval`/
  `world_call` via `Page.createIsolatedWorld` context ids cached per frame, never
  `Runtime.enable`); console signals keyed per run (`world::keyed`/`signal`); only
  `farble.js`, `clip.js`, greasemonkey, RPC `js.eval` and the viewer probe stay in the page
  world. Same-site cross-origin frames reachable (hints, frame-focus, scroll, gI, caret).
  Fixtures `tamper.html`, `frame-site.html`. megabox 194/194 vk+gl. 

- **1.16.0 published and installed** (2026-11-04, v1.16.0 = 705a752): saved passwords
  (`passwords.rs` Keychain FFI / `secret-tool`, `shell/passwords.rs`, `js/passwords.js` in
  the insert.js source, `<Ctrl-Shift-L>` = `:password-fill`, `ermine://passwords`,
  `passwords.save`); typed keys no longer reach the log. Never install gnome-keyring on
  megabox (D-Bus activation made every Chromium wait on an invisible unlock prompt).
  megabox 184/184 vk+gl. Building: `isolated` (Ermine JS in an isolated world, same-site
  frames), `bookmark-jump` (labelled bookmark picker).

- **1.15.0 published and installed** (2026-11-04): `]f`/`[f`/`gF` (`frame-focus`),
  scroll/`gi`/`gI`/insert-text follow Chromium's focus chain into frames (cross-site via
  `framemap.rs` + `frames.js`, tags learnt per `FrameSession`), hints in cross-site frames
  (100 ms `FRAME_WAIT`); insert-mode Escape reaches the page (one press closes a search
  dropdown; `<Ctrl-[>` leaves unseen); `config::offer_plugin_section` adds the plugin block
  to an existing config.toml once (`config-offered`); Ghostty gets the editor as
  `--initial-command` (no positional path: AppKit made it an "Allow Ghostty to execute"
  document). User must confirm Ghostty `:config-edit`. Test knob `ERMINE_TEST_BACKGROUND=1`
  (accessory app, never activated): test instances otherwise take the user's typing; the
  macOS perf A/B was skipped for that reason (builders' A/B both orders flat). Smoke main
  instance timer 90 -> 180 s. megabox 172/172 vk+gl.
- Next: passwords (builder running, 1.16.0: Ermine save/fill in Keychain / Secret
  Service), then PDF hints (low value: plugin-drawn links), drop `__ermine_*` page globals
  and `__ermineFrameTag`, WebRTC policy no-op under Alloy.

- **1.14.0 published and installed** (2026-11-04, v1.14.0 = cf37bf7): fingerprinting
  protection, `content.fingerprinting` standard (default) | strict | off, per site.
  `src/js/farble.js` is the first page script (`runImmediately: false`: run twice its
  noise cancels), seeded per run (per private window) and site of the top-level page
  (`location.ancestorOrigins` in frames); core `fingerprint.rs` (levels, site rule without
  the public-suffix list). Canvas/WebGL/audio readback noise, GPU model dropped, cores and
  memory reduced, short client-hint versions; strict adds generic WebGL, window as screen,
  no getBattery. WebGL patched lazily (eager cost 1 ms/document). Workers, fonts, WebGPU
  not covered. Headless Xvfb has no WebGL: WebGL checks macOS only. megabox 155/155 vk+gl;
  perf flat (page opens looked +5 ms in one order, -2..-15% swapped: order noise).

- **1.13.1 published and installed** (2026-11-04, v1.13.1 = 3815a77): caret mode in the
  focused document (same-site/cross-site frames via the frame's DevTools session, open
  shadow roots via `getComposedRanges`); caret keys send only the call (0.65 -> 0.5 ms);
  Linux spell checking names `spellcheck.dictionaries` from Accept-Language (CEF never
  fills it; macOS underlines with the system checker; right-click has CEF's default
  menu with suggestions). megabox 145/145 vk+gl.
- Next: password fill (ask the user's manager; `pass` works via `pass_fill.py`), then
  hints in cross-site frames / PDF. Follow-ups from 1.14.0: drop the page-visible
  globals `__ermine_insert`/`__ermine_signin`/`__ermine_clip` (they identify Ermine);
  `content.webrtc_ip_handling_policy` has no effect under Alloy (CEF never sets the
  renderer's `webrtc_ip_handling_policy`; `tools/testpages/webrtc.html` connects over UDP
  with `disable-non-proxied-udp`), local IPs are already mDNS names.

- **1.13.0 published and installed** (v1.13.0 = b1a4868): page scripts (insert.js, the
  safety checks, user CSS, greasemonkey) reach cross-site frames (`shell/frames.rs`:
  `Target.setAutoAttach` flatten + waitForDebuggerOnStart, resume always sent; flattened
  answers carry a trailing `sessionId` that CEF's result parser can't read, so
  `on_dev_tools_message` routes them); user CSS now applies to pages loaded after it is
  set; example plugins ship in the bundle (`plugins/`, `ermine-example-tabs`), the starter
  config has a Plugins section, `config.example.toml` kept current, starter `extras.toml`;
  search per window (`WindowSlot.search`); window order kept on restore
  (`others_in_order`, `Session::restore_order`); open ermine:// pages follow a theme
  change (`<style id="ermine-theme">`, `push_page_theme`); late `on_got_focus` echoes
  ignored (`stale_focus`, 500 ms) — the `:tab-select 1.3` flake was this real race.
  megabox 139/139 vk+gl; perf flat (memory, threads, processes), command line shown
  2.7 -> 3.1 ms in the quiet swapped run.
  - Found: `:tab-merge` already had `<Meta-p>M` since 1.5.0. "Teardown watchdog
    expired" (exit 2) is Chromium's 10 s limit in `cef::shutdown` waiting on helpers; it
    fires only when the CPU is saturated (load 40+); Ermine's own quit is ~30 ms.
  - Chromium 156.0.8078.81 (security) is out with no CEF build yet; ship it when one exists.

- **1.12.0 published and installed** (v1.12.0 = 1453a09; changelog fixed in the next
  commit): phishing and malware warnings, `ermine_core::safety` (lists as sorted FNV
  hashes, look-alike skeletons/typos, Microsoft sign-in signals, clickfix), `ermine://warning`
  (Go back / Continue once / Always allow), `ermine://security`, RPC `security.warning`.
  Lists download after the first page when a day old and with `:adblock-update`. A command
  the page shows (copy button next to `curl | sh`) is not a trap unless it has the
  "not a robot" comment. megabox 121/121 vk+gl; +2 MB main, no new threads.
  Known gaps: cross-site iframes (OOPIF) don't get the page scripts; Linux clipboard
  clearing verified from the log only.

- **1.11.0 published and installed** (v1.11.0 = ce42551): `colors.theme` (ermine, light,
  catppuccin-mocha/latte, gruvbox-dark/light, nord, tokyo-night; `ermine_core::themes`,
  `ui::Palette` resolved in `apply_config`), 66 `colors.*` keys now drawn, `ermine://themes`
  switcher, themed `ermine://` pages; fixed `ermine://` pages in private windows
  (`scheme::register_on` per private request context). megabox vk 109/109, gl 109/109 on
  rerun (`:tab-select 1.3` flaked once on gl).

- **1.10.0 published and installed** (v1.10.0 = 5aafad3): third-party cookies blocked by
  default (`no-3rdparty`; `[[pattern]] "content.cookies.accept" = "all"` allows them on a
  top-level site via `*,SITE` entries written into
  `profile.content_settings.exceptions.cookies`, `site_settings.rs`); private windows no
  longer write per-origin ALLOW exceptions; `content.tracking_params` (Brave's query
  filter list, `utm_*` opt-in; `ermine_core::urlclean`, fuzz target `urlclean`);
  `content.https_upgrade` on Chromium's HTTPS-Upgrades (policy prefs; `upgrade.rs`
  refuses cert errors on upgraded navigations so they fall back; the 15-day fallback
  list is emptied each start). megabox 105/105 vk+gl. The smoke HTTPS check counts
  `ermine::upgrade` debug lines: Chromium's preconnect opens sockets to a learned https
  origin, so counting listener connections was flaky. The user still has to verify
  Teams/Outlook/SharePoint sign-in with third-party cookies blocked.

- **1.9.0 published and installed** (v1.9.0 = 83b955d): `content.retention.keep` /
  `forget_after` (off by default), `ermine://retention`, `:retention-forget`; also fixed
  the first page of a new tab missing from history, and a wipe drops the forgotten sites'
  closed tabs from the undo list. megabox 102/102 vk+gl. Known limits: frame storage
  pairs only for this run, HTTP cache not cleared, CHIPS cookies untested.

- **1.8.0 published and installed** (v1.8.0 = 7bf7cf9): `window.fullscreen`; `fullscreen
  --leave` (Escape) leaves only page element fullscreen; starter `config.toml` of commented
  examples (`ermine_core::config::CONFIG_TEMPLATE`), written when missing or only the old
  one-line header (the user's file was exactly that). megabox 99/99 vk+gl.
- **1.7.2 published and installed** (v1.7.2 = d0b2cb8): CEF 156.0.15 / Chromium
  156.0.8078.80, no API changes. Chrome stable is at 157 on macOS: next CEF update when
  a 157 CEF build exists. A/B 1.7.1 vs 1.7.2 not run yet (machine was busy with builders;
  1.7.1's dist was deleted, download it from the release to run it).
- **In flight (builders, worktrees):**
  - `retention` branch: `content.retention.keep` / `forget_after` (minutes, 0 off),
    `ermine://retention`, `:retention-forget`; the user's spec "domains whose history and
    data stay; the rest wiped after a 30 min window, configurable". -> 1.9.0.
  - `privacy` branch: third-party cookies blocked by default (with per-site allow for
    corporate SSO, or stay `all` if CEF can't), `content.tracking_params` stripping,
    `content.https_upgrade`. Then phishing warnings (the parked risk engine) designed with
    the user.
- **User asks queued:** themes ("some love and themes": ready-made colour themes and a
  switcher) after the security items; the user's Brave comparison is answered (gaps:
  patch lag, 3P cookies, fingerprinting, link tracking, HTTPS upgrade, Safe Browsing).

- **1.7.1 published and installed** (v1.7.1 = cbbd763), from the user's reports: Escape
  "closes the browser entirely" (twice, at work) and caret movement "not fluent".
  - Escape: since 1.6.0 pages see a bare Escape; a page that `window.close()`s on Escape
    took its tab (Chromium allows it for one-history-entry tabs; CEF cannot veto) and left
    an empty window. `Shell::page_closed` reopens non-popup tabs/panes unless
    `content.javascript.can_close_tabs` (3 per 10 s for closes not following a key),
    popups still close, an empty window follows `tabs.last_close`. Repro pages: scratch
    `esc/www/close.html`, `closeonload.html`, popup via `click-element`. Not confirmed
    which work site did it: ask the user if it recurs.
  - Caret: editor-style scrolloff (3 lines, least scroll, instant; far jumps centred),
    caret in page coordinates. Wikipedia 80 held `j`: 7 jumps up to 735 px -> 34 scrolls,
    mostly one line. Key->frame 1-3 ms on both. perf.py has caret rows.
  - Never use `cargo xtask keys --front` while the user is at the machine: it took their
    typing into a test window (2026-11-02).
  - Next: the security revisit with the user.

- **1.7.0 published and installed** (v1.7.0 = 3514a73): `qt.chromium.process_model`
  defaults to `process-per-site` (the user's decision 2026-10-30: "the benefits outweigh
  the negatives"). Release A/B vs 1.6.0: 10 tabs 597 -> 361 MiB, 16 -> 8 processes, 234 ->
  130 threads; 2 tabs/3 panes 9 -> 8 processes, 135 -> 123 threads; idle CPU all 0.95 ->
  0.60%; new tab 35 -> 28 ms. smoke's discard check uses localhost (a site of its own);
  perf.py's model variants name their model. megabox 97/97 vk+gl; macOS live check.
  - Next: the security revisit with the user (parked risk engine etc.); remaining speed
    misses: new tab 28 ms (target 25), idle CPU main 0.45% (now under the 0.5% target).
- **1.6.0 published and installed** (v1.6.0 = da5225d), from the user's second day of use
  and "our thread management, memory and being snippy is key":
  - Threads (release A/B vs 1.5.1): 1 tab 132 -> 111, 2 tabs/3 panes 159 -> 138, 10 tabs
    265 -> 233; browser process 53-55 -> 43-45; Ermine's own idle threads 7 -> 2 (one
    poll-based `rpc-io`, history worker exits after 20 s idle, one thread per watched
    process). Chromium: HangWatcher, stack profiler, WebUSB detection off. Processes
    unchanged (7/9/16): the spare renderer stays (new tab 21 -> 125+ ms without it).
    perf.py counts processes/threads per kind; GUIDE explains the processes.
  - Escape in normal mode also reaches the page (menus close); Escape clears every search
    highlight; caret mode: arrows = hjkl, Shift-arrows select, sensible start, `;c` and
    `f` (in caret) jump by hint, `/` inside caret; `V` fixed (chains mode-checked per
    command); the Chromium alert says "Nothing to do".
  - megabox 97/97 vk+gl; macOS live check (menu Escape, search clear, caret arrows, hint
    follow, hot swap).
  - (Decided, 1.7.0) default `qt.chromium.process_model`
    (process-per-site, user's shape 9 -> 8 processes, 139 -> 126 threads, 308 -> 282 MiB;
    article page 10 -> 8, 148 -> 125, 325 -> 270), tradeoff: same-site tabs share a crash
    and a heavy tab slows its siblings.
  - Open: idle CPU 0.73% (target 0.5%) and new tab 28 ms (target 25) in this A/B; caret in
    frames/shadow roots; search stop across windows (`find_host` active window only).
- **1.5.1 published and installed** (v1.5.1 = 31a819b, docs after it): hints answer with
  a count, the page keeps the element table, `fire(id)` gets description + click point in
  one call, labels from one constructed stylesheet, followed hint's labels stay until the
  click is acked (`stop(seq)`). Release A/B (`perf.py --ab`, 3x8): `f` 21.1 -> 9.8 ms,
  follow 19.3 -> 3.4 ms. megabox 97/97 vk+gl; macOS live check incl. keyed `f` follow and
  hot swap. `tools/perf.py --ab` is now step 1b of RELEASING.md.
  - Next key-latency work: typed character (4.8-4.9 ms) and keyhint (4.5-5.6 ms) are over
    the 4 ms target in both bundles; new tab 33 ms in A/B (target 25).
  - Found, not fixed (same on 1.5.0): after a rapid hint opens a background tab, harness
    keys stop reaching Ermine (RPC still works; maybe the hidden browser takes first
    responder); `click-element`'s first click sometimes lost right after a load.
  - Then: the security revisit with the user.
- **1.5.0 published and installed** (v1.5.0 = 281ef6f, docs 99fc908; "memory and speed",
  the user's goals of 2026-10-29). Tab discarding (`tabs.discard.after`, `:tab-discard`,
  lazy session restore, pane ids over RPC), `qt.chromium.process_model` /
  `low_end_device_mode` (10 tabs 576 -> 316 / 282 MiB), startup 3.5 s -> 0.59 s (passkey
  XPC), no idle redraws, idle CPU 1.28 -> 0.23%, completion in the key's frame, frame
  pacing, no scroll animation, compact blocked hosts; the Chromium update alert
  (`chromium.update_check.enabled`, `ermine://version`, `cargo xtask cef-check`); rough
  edges (dead keys, per-site JS/images/cookies at navigation, 39 settings implemented, 210
  listed as having no effect in `support::UNSUPPORTED`); ermine-app clippy-clean (gate is
  now `-D warnings`); Linux tarballs and `packaging/arch` dropped. megabox 97/97 on Vulkan
  and GL; macOS live check incl. hot swap; `docs/PERFORMANCE.md` has the 1.5.0 column.
  - (Done in 1.5.1) hints missed their 16 ms target (20-23 ms for 500 links, follow 17 ms). Not a
    regression: interleaved A/B of the speed tip and the merged tree match; single runs
    swing 10-24 ms. Breakdown and the three fixes are in PERFORMANCE.md "Not done yet";
    `scratchpad/hintperf/diag.patch` is the instrumented build. New tab (20-29 ms) is the
    same noise. perf.py should run the latency section interleaved / more runs so one
    lucky run is not a reference.
  - Then: the security revisit with the user (parked risk engine etc.).
  - CEF: 156 branch at .80 (macOS), no CEF build past .48; ship it as its own release.
  - Unverified: macOS memory-pressure discard (`sudo memory_pressure -S -l warn`), the
    teardown watchdog (`_exit(2)` when `cef::shutdown` > 10 s; timing now logged).

## State (2026-10-29)

- **1.4.0 published** (v1.4.0 = 5aed48c), from the user's first day of real use: `/` and `?`
  search (never worked: the command line ran `/foo` as a command), ⌘F/⌘G, `match N of M`,
  caret copy from a search match; hot-swap `install.sh --upgrade` (save `_upgrade`, quit,
  replace, relaunch, restore windows/tabs/panes + window geometry; `ERMINE_NO_RESTART`);
  `ermine-extras` bundled and started by default (`extras.enabled`, keys `<Space>o/p/T`);
  start-page "Getting around" row, F1 searchable by description, "Coming from Chrome" in
  the guide; bookmark-folder prompt fixed (was pushed off-screen), `:bookmark-folder-new`,
  `gM` moves an existing bookmark; PDFs (Chromium viewer, already inline) scroll with keys.
  megabox 85/85 on Vulkan and GL; macOS live check incl. a real hot swap of a scratch
  install. **Not installed on the user's Mac by me**: the upgrade now restarts their
  running browser, so the user runs it (first swap from 1.3.0 restores windows but not
  their positions).
  - Open from 1.4.0: "Teardown watchdog expired" (exit 2) on some quits, not in our code
    (Chromium?), seen by two builders, base not checked; Linux yank may not survive
    without a clipboard manager (arboard on X11); keys sometimes stopped reaching a
    background test instance after a prompt (harness artefact?); `:tab-merge` has no key;
    hints do not reach inside the PDF viewer; with 3+ windows the non-active windows'
    order rotates after a restore.
- **1.3.0 published and installed** (v1.3.0 = 51d5738: JSON and Markdown viewers in the
  page's own origin, `content.viewer.json`/`.markdown`; CEF pump stall after a long pump
  fixed; megabox 76/76 on Vulkan and GL). Everything the user ordered on 2026-10-28
  (memory pass, security pass, the Chromium plan, now "harden and keep") is done.
- **1.2.0 published and installed** (v1.2.0 = 56b6c8f: `content.javascript.jit` per site
  through Chromium's JAVASCRIPT_JIT content setting, no restart; `fuzz/` with 9 cargo-fuzz
  targets, 5 core fixes; megabox 71/71 on Vulkan and GL). The security plan's items 1-6
  are all done; what remains is the standing CEF routine (`cargo xtask cef-check` first in
  every release).
- **1.1.3 published and installed** (v1.1.3 = 19f6e92, first security pass: items 1, 2,
  4, 5 of `security-hardening.md`; megabox 70/70 on Vulkan and GL). 1.1.2 = 7f05215 (memory
  pass), 1.1.1 = 094568b, 1.1.0 = 3aa7871. macOS assets only; installed in /Applications
  (unsigned).
  - Sandbox on (macOS Seatbelt; Linux namespaces + seccomp-bpf), site isolation on, now
    checked at startup. Device APIs off, `ermine://` display-isolated, 13 audit findings
    fixed (worst: command injection via `ermine://bookmarks` links). `docs/SECURITY.md`.
  - CEF: already newest (156.0.14, crate 156.2.0), but Chrome's 156 branch is at .75 and
    CEF has no build past .48. Ship the next CEF build as its own patch release as soon as
    `cargo xtask cef-check` shows one.
  - A hung throwaway test instance (pid 15424, scratchpad/sec/Baseline.app, frozen by the
    Bluetooth bug before the fix) was left for the user to kill.
  - Memory numbers (1.1.2, release, footprint): idle 226 MB, 10 real sites 1238 MB vs
    Chrome 1325 MB. Proposals only: tab discarding (~70% saving; needs pane-id indirection
    over RPC), `--process-per-site` opt-in via `qt.chromium.process_model`.
- **Linux uploads** (1.1.0 to 1.1.3 tarballs built on megabox) are blocked by the
  permission check; the user decides whether to drop them from the ritual or run the
  upload themselves.
- **Candidates for next (not started; the user picks):** the docs builder's findings
  (`[[`/`]]`, `tab-focus stack-*`, `prompt-fileselect-external` bound but unimplemented;
  per-site JS/image toggles applied only at browser creation; ~257 settings never read;
  PKGBUILD deps), tab discarding, a `--process-per-site` opt-in, the next CEF build.
- **Known gaps from 1.1.0:**
  - spellcheck: CEF `set_preference` returns 0 for every pref; Alloy shows no underlines;
  - notifications: permission wired, macOS banner display not verified;
  - `auto_save.session` defaults to false, so there is no crash restore unless the user sets it;
  - `shell.rs:5108` has an unused assignment `seen` (Linux warning);
  - 24 clippy lints in ermine-app predate this work (clippy 1.98).
- **No CI gate. Keep it lean. Disk rules** (memory: feedback-disk-hygiene).

## After 1.1.0 (the user's order, 2026-10-28)

1. ~~Memory usage pass~~ (done in 1.1.2).
2. Security pass (items 1, 2, 4, 5 done in 1.1.3): `docs/plans/security-hardening.md`, in this order:
   - the CEF update routine (`xtask cef-check`) and the move to the newest CEF;
   - verifying the sandbox and site isolation;
   - device-API denials;
   - the Ermine-layer audit;
   - the per-site JIT setting;
   - fuzzing.
3. `docs/plans/no-chromium.md` is written and **shelved**: the user keeps Chromium for the
   experience, hardens it, and customises Ermine.

Also queued: the built-in JSON and Markdown viewers, in Rust (`ermine_core::markdown`
exists), and the docs builder's findings: about 257 settings never read; `[[`/`]]`,
`tab-focus stack-*` and `prompt-fileselect-external` bound but not implemented; per-site JS
and image toggles applied only at browser creation; PKGBUILD may miss libxkbcommon-x11,
libxcursor and libxi.

## Ideas parked (the user wants to think on them)

- A local scam/fraud-style risk engine. It would score navigations and page behaviour
  against the user's own baseline (history and bookmarks):
  - look-alike domains;
  - a password field on a new domain;
  - a Microsoft sign-in page on a host that is not an Entra authority;
  - clipboard writes without a gesture;
  - installers from brand-new domains;
  - threat lists (URLhaus, OpenPhish) through the adblock engine.

  Actions would scale with the score (hint, ask, block), each alert would say why, and alerts
  would show on `ermine://security` and go out as RPC events. It fills a real gap: CEF has no
  Safe Browsing. Proposed as security-plan item 7; the user said "lets revisit that".
