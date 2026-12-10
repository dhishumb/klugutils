# Performance

Ermine is Chromium plus a Rust layer, and it is measured against itself, release by
release: how fast it starts, how much memory and CPU it takes, and how long a key takes
to change the screen. `tools/perf.py` takes every number below; rerun it for each
release and add a column.

## Running it

```sh
cargo xtask bundle --release
python3 -I tools/perf.py --adblock-cache ~/.cache/ermine-perf --json perf-new.json \
    --compare perf-old.json          # --app OTHER.app measures another bundle
```

It takes about 15 minutes. `--only startup,session,latency,pages,models` picks
sections, `--runs N` (default 5) the repeats, `--keep` keeps the throwaway profiles and
their logs. Every instance gets a fresh `ERMINE_DIR` with 5000 history entries, its own RPC
socket and local pages from a server inside the script, and is ended with RPC `quit`.
`--adblock-cache DIR` copies the block lists into each profile (an empty DIR is filled by
one `:adblock-update`, the only network use).

To compare two bundles, run them interleaved:

```sh
python3 -I tools/perf.py --app OLD.app --ab NEW.app --rounds 4 --only latency --runs 8 \
    --adblock-cache ~/.cache/ermine-perf --json ab.json
```

`--ab` measures A (`--app`) and B in turn, `--rounds` times (default 4), takes each
round's medians as one sample and prints the median of the round medians for both, with
the change and the load average after every round. That is the comparison to trust: one
bundle's runs minutes apart differ by up to 2x, so a new run against an old `--json` file
says more about the machine than about the change.

- **Release builds only.** The dev profile builds `ermine-app` at `opt-level = 1`: a
  blocking decision took 131 µs there and 3 µs in a release build.
- **Noise.** Close other heavy work (builds, video), stay on one display, and keep the
  machine on power. The table header prints the load average. Repeat a section and take
  the median of the repeats: memory and idle CPU are one sample per session, and two
  sessions minutes apart differed by 10 MiB and 1% CPU. The first launch of a newly
  built bundle is not measured (macOS scans a new executable, 2 s).
- **Keys.** macOS posts them with `cargo xtask keys --pid` (the terminal needs the
  Accessibility permission); Linux uses `xdotool`, which needs a window manager. The other
  sections run under a bare Xvfb.
- **Latency** is read from Ermine's log (`ermine_perf` lines: `key in`, `key done`,
  `frame`, `completion`, `address`, `loading`) and from wall-clock stamps the test pages
  take (scroll and visibility events, hint labels added, navigation start), one clock.
  A release without those log lines prints `-` for them.
- `ERMINE_BENCH_LISTS=DIR cargo test --release -p ermine-app should_block_cost --
  --ignored --nocapture` times one blocking decision against real lists.

## The metrics

| Metric | What |
|---|---|
| startup cold / warm | process start to the first page's load end; fresh profile / second start |
| new tab | `:open -t` of a local page to its load end |
| heavy page | 300 images, 65 scripts (5 of them EasyList blocks), 20 stylesheets: load time with blocking off and on |
| memory | footprint (macOS) or PSS (Linux) of every process, with 1 tab and with 10, per process kind (`tools/memstat.sh`) |
| idle CPU | 10 tabs, 60 s untouched: the browser process and all processes; CEF pumps and chrome redraws per second |
| busy tabs | 10 background tabs running a 60 Hz `setInterval` animation, then one of them visible |
| key latency | key event to the screen change: command line, typed character with the completion, scrolling, keyhint, hints, following a hint, `o` URL, statusbar URL, tab switch |
| pages | `ermine://start`, `keys`, `bookmarks` and a local page to load end; an RPC `js.eval` round trip |
| process models | renderers and memory for 10 tabs of two sites in each model; a page with a cross-site iframe (site isolation) |
| processes and threads | processes, and threads of all of them and per process kind (`tools/memstat.sh`), with 1 tab, with 2 tabs of 3 panes (the first tab split in two, two sites) and with 10 tabs |

## Targets

| Metric | Target | 1.4.0 | 1.5.0 | 1.5.1 | 1.6.0 | 1.7.0 |
|---|---|---|---|---|---|---|
| startup, warm (macOS) | ≤ 600 ms | 3509 ms | 585 ms | not remeasured (path untouched) | 546 ms | 527 ms |
| new tab | ≤ 25 ms | 23 ms | 20–29 ms (noisy, see below) | unchanged | 28 ms (1.5.1 29 ms in the same A/B) | 28 ms (1.6.0 35 ms in the same A/B) |
| blocking on, heavy page | ≤ 3% slower than off | within noise | within noise | unchanged | within noise | not remeasured |
| idle CPU, 10 tabs, browser process | ≤ 0.5% | 2.5% | 0.23% | unchanged | 0.73% (1.5.1 0.77% in the same A/B) | 0.45% (1.6.0 0.55%) |
| chrome redraws at idle | 0 | 9–11/s | 0 | unchanged | 0.22/s | unchanged |
| 10 busy background tabs, all processes | ≤ 2.5% | 3.7% (Linux 83%) | 1.5% (Linux 0.2%) | unchanged | 2.2% | 0.8% (1.6.0 2.0%) |
| browser process, 10 tabs | ≤ 100 MiB | 113 MiB | 104 MiB | unchanged | 98 MiB | 109 MiB (1.6.0 112 MiB) |
| any key to the screen, slowest (hints aside) | ≤ 4 ms | 8.9 ms (completion; dev build) | 3.7 ms (keyhint, after its delay) | 4.9 ms (typed character; 1.5.0 4.8 ms in the same A/B) | 3.0 ms (keyhint, after its delay) | unchanged |
| hint labels on 500 links | ≤ 16 ms (a 60 Hz frame) | 10 ms (dev build) | 20–23 ms: **missed** | 9.8 ms | 5.2 ms (1.5.1 4.8 ms in the same A/B) | 7.5 ms (1.6.0 7.1 ms, rounds overlap) |
| hint key to navigation start | ≤ 10 ms | 11.9 ms (dev build) | 17–18 ms: **missed** | 3.4 ms | 2.3 ms (1.5.1 2.4 ms) | 3.5 ms (1.6.0 3.2 ms, rounds overlap) |
| threads, 2 tabs of 3 panes, all processes | ≤ 140 | - | - | 154; 135 after the thread work below | 138 (1.5.1 159) | 123 (1.6.0 135) |
| threads, browser process (1, 3 or 10 pages) | ≤ 45 | - | - | 53–55; 44 after | 43–45 (1.5.1 53–55) | 43–45 |
| Ermine's own threads in the browser process, idle, `ermine-extras` running | ≤ 2 | - | - | 7; 2 after | 2 | 2 |

The thread targets are taken where `perf.py` counts them, 8 to 10 s after the pages
loaded. Chromium's worker pools grow when there is work and keep their threads, so the
same session counts 10 to 20 more a minute later (the user's shape: 139, then 154 after
60 s idle). 140 is the 135 measured plus that much room; the browser process's 44 are 16
foreground workers Chromium sizes for itself, its I/O, network-change and cache threads,
and Ermine's two.

## Results

macOS 27.0, M1 Max, 64 GB, release bundles, medians of five runs. "1.5.0 (speed)" is
the speed work alone, run back to back with 1.4.0 (load average 3 to 5 from other work on
the machine; the session section three times, startup twice); "1.5.0" is the published
bundle with everything else in the release merged (one full run, load average 3.9):

| Metric | 1.4.0 | 1.5.0 (speed) | 1.5.0 |
|---|---|---|---|
| startup cold | 3544 ms | 561 ms | 647 ms |
| startup warm | 3509 ms | 511 ms | 585 ms |
| new tab | 23 ms | 22 ms | 29 ms |
| heavy page, blocking off / on | 227 / 218 ms | 224 / 221 ms | 206 / 224 ms |
| memory, 1 tab, all / browser process | 242 / 94 MiB | 239 / 89 MiB | 233 / 93 MiB |
| memory, 10 tabs, all / browser process | 597 / 113 MiB | 587 / 100 MiB | 548 / 104 MiB |
| idle CPU, 10 tabs, browser process / all | 2.48 / 3.10% | 0.72 / 1.43% | 0.23 / 1.03% |
| 10 busy background tabs, browser process / all | 2.00 / 3.67% | 0.57 / 2.10% | 0.40 / 1.53% |
| one busy tab visible, browser process / all | 6.4 / 31% | 1.2 / 23% | 1.1 / 30% |
| RPC `js.eval` round trip | 1.45 ms | 1.06 ms | 1.29 ms |
| 10 tabs `process-per-site` | 621 MiB (setting ignored) | 366 MiB | 316 MiB (282 MiB with `low_end_device_mode`) |

Key latency, macOS. 1.4.0 has no `ermine_perf` lines, so its column is a dev build of
1.4.0 with only those lines added, against a dev build of the speed work; then the speed
work's release bundle, and the published 1.5.0 bundle:

| Key | 1.4.0 (dev) | speed (dev) | 1.5.0 (speed) | 1.5.0 |
|---|---|---|---|---|
| `:` to the command line | 5.6 ms | 3.3 ms | 2.6 ms | 2.8 ms |
| typed character, completion filtered | 1.0 ms, list 8.9 ms | 3.1 ms, same frame | 2.8 ms | 3.0 ms |
| completion rebuild per key (CPU) | 2.5 ms | 0.3 ms | 0.4 ms | 0.4 ms |
| `j` `k` `<Ctrl-d>` `gg` `G` to the scroll | 0.7–1.0 ms | 0.7–1.0 ms | 0.7–1.1 ms | 0.6–1.1 ms |
| `<Down>` (Chromium's own) to the scroll; its animation | 10.5 ms; 133 ms | 0.7 ms; none | 0.6 ms; none | 0.5 ms; none |
| key handled in Ermine (CPU) | 0.08 ms | 0.08 ms | 0.08 ms | 0.08 ms |
| keyhint, after `keyhint.delay` | 1.8 ms | 3.8 ms | 3.0 ms | 3.7 ms |
| `f` to hint labels (500 links) | 10.0 ms | 10.1 ms | 12.4 ms | 22.8 ms |
| hint key to navigation start | 11.9 ms | 7.0 ms | 9.4 ms | 16.5 ms |
| `o` URL Return to navigation start | 1.2 ms | 1.2 ms | 1.2 ms | 1.3 ms |
| URL change to statusbar frame | 5.1 ms | 2.7 ms | 2.4 ms | 2.0 ms |
| `J` `K` `<Meta-3>` to the page's next frame | 2.1–2.3 ms | 2.3–2.6 ms | 2.3–2.5 ms | 2.3–3.5 ms |

The two hint rows and new tab are noise, not a slowdown: the same bundle lands near 10 ms
in one run and near 20 ms in the next (the speed work's own five runs of `f`: 23.8, 12.4,
9.3, 18.2, 10.9 ms). Run interleaved, A B A B, the speed work alone and the merged tree
measure the same: `f` 22.0 against 22.8 ms, following 17.8 against 17.5 ms, a new tab 28
against 28 ms. The page side follows the CPU's state: the hint discovery script took 5.6 ms
on an idle machine and 2.9 ms with one other core busy. The hint work after 1.5.0 ("What
was found", "After 1.5.0") brought both rows under their targets.

Linux, megabox (Arch, x86_64, Xvfb, software rendering), 1.5.0 before the final merges, three runs: a
release bundle before the X11 visibility fix gave startup 219 ms cold and 218 ms warm,
`ermine://` pages 12 to 14 ms, and 634 MiB for 10 tabs (567 MiB with `process-per-site`);
a dev bundle with it gave a new tab in 14 ms, the heavy page in 98 ms (blocking off) and
105 ms (on), idle CPU 0.13% (browser) and 0.53% (all), and 0.2% for 10 busy background
tabs, which took 83% before the fix.

## What was found

Fixed:

- **Startup (macOS), 3.5 s to 0.5 s.** Creating the profile inside `cef::initialize`
  asked macOS's passkey agent over a synchronous XPC whether the device is set up for
  passkeys (the default of Chrome's "create passkeys in iCloud Keychain" preference): 2.1
  to 2.9 s on the main thread, found by sampling the start and symbolizing the stack with
  CEF's release symbols. `--disable-features=WebAuthnICloudKeychainUseDeviceConfiguredForPasskeys`
  (`early::MAC_DISABLED_FEATURES`) makes Chromium ask iCloud Drive's token instead.
  The harness this was measured in may make that XPC slower than a desktop session does.
- **The chrome redrew 10 times a second.** `tick` runs at every wake-up, which is every
  CEF heartbeat (30 Hz) while Chromium works, and its `process_mode_events` asked for a
  redraw each time. It now redraws only when a mode event happened.
- **A frame drawn within a refresh of the previous one blocked the main thread** in
  `get_current_texture` until the display took the last one (two swapchain images), with
  CEF's pump, keys and RPC waiting: a burst of `js.eval` calls was answered one per 16 ms,
  and the statusbar showed a new URL 13 ms late. Such a frame is now drawn when an image
  is free (`Gfx::not_before`), the main thread free meanwhile.
- **Completion one frame behind the typed character, and 2.5 ms of work per key.** The list
  is refiltered before the frame is painted (egui runs a second pass), its history,
  sessions and bindings are copied once per command line instead of per key, and the
  panel no longer clones every row each frame.
- **Chromium's own scrolling animated** (arrow keys, Space, the wheel) over 130 ms though
  `scrolling.smooth` is off; it is passed as `--disable-smooth-scrolling`, as qutebrowser
  does. (Since 3.1.0 the setting is on by default: the animation is wanted, the jumps
  felt choppy next to Chrome. `<Down>` then animates over about 130 ms again.)
- **Background tabs on Linux were never hidden to Chromium**, so they rendered every frame:
  X11 tells Chromium a view is hidden when it is covered, not when it is unmapped.
  `relayout` raises the shown panes before it unmaps the others, and a pane created
  hidden starts one pixel small. Ten busy background tabs: 83% of a core to 0.2%.
- **Blocked hosts in a third of the memory**: 77,000 hostnames as one sorted string with
  offsets (1.8 MiB) instead of a `HashSet<String>` (5.1 MiB), and no allocation per
  lookup. The adblock engine itself takes 5.9 MiB.

Measured and left alone:

- Blocking costs 3 µs per request in a release build (1 ms for the heavy page's 380
  requests); with blocking on, every request getting a `ResourceRequestHandler` made no
  difference that showed above the noise.
- `BrowserHost::was_hidden` does nothing for windowed browsers (CEF documents it for
  windowless rendering only; on Linux it changed neither `document.visibilityState` nor
  the CPU). macOS's `setHidden:` already hides a pane to Chromium: 10 busy background tabs
  cost 2% together, one visible one 20%.
- `--renderer-process-limit=2`: 10 tabs of two sites took 312 MiB of renderers instead
  of 336 MiB (site isolation keeps the sites apart anyway); `process-per-site` took 102 MiB.
- The CEF pump at idle, 7 to 16 wake-ups a second with 10 tabs, is CEF asking for work;
  the browser process's remaining 0.7% idle CPU is mostly Chromium's own.
- A chrome change made on a timer (the keyhint after `keyhint.delay`) is drawn after the
  CEF pump that runs in the same loop iteration: 2.6 to 9 ms seen, 3 ms median.

1.5.1 (the release bundles, `--ab --rounds 3 --runs 8 --only latency`, load average 1.8
to 3.3): `f` 21.1 to 9.8 ms, following 19.3 to 3.4 ms; command line 2.7 and 2.7 ms, typed
character 4.8 and 4.9 ms, statusbar 1.9 and 1.7 ms, tab switch 3.0 and 2.7 ms. Keyhint
4.5 and 5.6 ms, with its rounds overlapping (3.6–5.5 against 5.4–5.7 ms): it is drawn on a
timer after the CEF pump, which hints do not touch. The two rows above 4 ms in both
bundles, the typed character and the keyhint, are the next key-latency work.

Found for 1.5.1:

- **Hints on 500 links, `f` 22.5 ms to 10.4 ms and following one 18.3 ms to 3.3 ms**
  (key to the labels' insertion, and last hint key to the next page's navigation start;
  1.5.0 against the change, interleaved, 4 rounds of 8 runs, medians of the round
  medians, load average 3 to 6.6; per round `f` 21.3–24.4 against 9.2–10.6 ms and
  following 16.2–19.3 against 3.1–3.5 ms). From an instrumented build, `f` spent: the
  discovery script 5–6 ms, its 130 KB answer back to the browser process 4.7 ms (V8
  serialisation and CEF's JSON parse), building the session 2.3 ms, the label script
  1.7 ms, 500 labels drawn 6 ms. Following spent 3 ms in the key handler, 10 ms in the
  click-time `prepare` round trip and 5 ms from the mouse events to the navigation. What
  changed:
  - `find` answers with the count (the texts in number mode, descriptions for word hints)
    and keeps the elements page-side; a fired hint gets its element's description and its
    click point by index in one call (`fire`). The answer is 60 bytes instead of 130 KB.
  - The labels come back as an array of texts by element index, styled by one
    constructed stylesheet (CSSOM, so a `style-src` CSP allows it) instead of a long
    inline style per label, and built off the document before they are attached: 2.7 ms
    for 385 labels instead of 6. They are still drawn in a second call: letter labels
    depend on the count (scattered labels are not a prefix of a longer list), so drawing
    them in the discovery call would mean the core's label logic in JavaScript.
  - Following showed every label again before it clicked: a completed hint clears the
    keystring (all labels visible) before `hint-follow` runs, and that redraw, the label
    removal and the `prepare` hit test, which then had to lay the page out again, ran
    back to back in the page (the 10 ms). Keystring label changes are now pushed once the
    key's mode events are done, only changed labels are sent, a redraw right before
    leaving the mode is skipped, and a followed hint's labels stay up until its click is
    handled (they take no pointer events). The key handler takes 0.15 ms, `fire` 0.3 to
    1 ms in the page.
  - Calls on a running session are no longer prefixed with the 28 KB script: they only
    mean something on the document `find` ran in, so they are guarded instead.
  Measured with `perf.py --ab`, which this work added: the earlier single runs of one
  bundle ranged from 9 to 24 ms for `f`.

## Processes and threads (after 1.5.1)

1.6.0 against 1.5.1, release bundles, `--ab --rounds 3 --only startup,session,latency`
(load average 2.3 to 4.8): threads 132 to 111 with 1 tab, 159 to 138 for 2 tabs of 3
panes, 265 to 233 for 10 tabs; the browser process 53–55 to 43–45; processes unchanged
(7, 9, 16); memory, startup, page loads and every key row within the spread between
rounds. Idle CEF pumps read 7.4 against 10.5 a second, with overlapping rounds (6–14
against 9–11) and idle CPU of all processes lower (1.67 to 1.23%).

A report from a user: two tabs, the first with two panes, showed many processes, several
with 50 or more threads. Every process of that shape, from a fresh profile with the
default config, three local pages on two sites, counted 10 s after the last load (single
runs; threads with `proc_pidinfo`, footprint as above):

| Process | Why it exists | 1.5.1 threads | after | MiB |
|---|---|---|---|---|
| browser (`ermine`) | the window, keys, commands, Ermine's pages and RPC, and Chromium's browser side | 54 | 44 | 84–86 |
| GPU | compositing and drawing for every page and the chrome | 18 | 16 | 56 |
| network service | every request, out of process | 17 | 15 | 26 |
| storage service | local storage, IndexedDB, cache storage | 12 | 11 | 20 |
| renderer, tab 1 pane 1 (127.0.0.1) | the page, sandboxed | 15 | 14 | 31 |
| renderer, tab 1 pane 2 (localhost) | a second site | 16 | 13 | 30–31 |
| renderer, tab 2 (127.0.0.1) | its own browsing instance (`process-per-site-instance`) | 14 | 13 | 34 |
| spare renderer | kept ready for the next tab or site | 13 | 12 | 26 |
| `ermine-extras` | `:jump`, `:pr`, `:term` (one thread at idle) | 1 | 1 | 1.3 |
| **total**, 9 processes | | **160** (177 after 60 s idle) | **139** (154) | 308–312 |

With an article whose iframe is from the other site in place of the first pane, the
frame gets a renderer of its own: 10 processes, 172 threads before and 148 after. A fresh
start on `ermine://start` (idle defaults, 60 s untouched): 7 processes, 147 threads before
and 113 after. While a page plays sound an audio service process (12 threads, 25 MiB)
joins; it stays after playback stops. No crashpad handler runs (CEF starts one only with
a crash reporter configured), and none of the media router, optimization guide,
on-device model, component updater or Safe Browsing services starts in CEF.

The browser process's threads by name, idle with `ermine-extras` and one RPC client:

- **Ermine, 1.5.1 (9):** `rpc-accept`; `rpc-read-N` and `rpc-write-N` per connection
  (4); `history`; `startup script-N` waiting on `ermine-extras` plus two unnamed threads
  reading its stdout and stderr.
- **Ermine, after (2):** `rpc-io` (the listener and every connection, in `poll`);
  `startup script-N` (reads both pipes, then reaps). `history` runs only for 20 s after
  a visit, title or deletion.
- **Chromium, cut:** `HangWatcher` (in every process), `StackSamplingProfiler` (browser,
  GPU, network, one renderer), `UsbEventHandler` and `org.libusb.device-hotplug`.
- **Chromium, kept:** `CrBrowserMain`, `Chrome_IOThread`, 16 `ThreadPoolForegroundWorker`
  (Chromium's browser pool, at least 16 whatever the core count), background, utility and
  single-thread pool workers, `NetworkConfigWatcher` ×4 and `NetworkNotificationThreadMac`
  (network changes), `CacheThread_BlockFile`, `CompositorTileWorker1`, `MemoryInfra`,
  `PerfettoTrace`, `CrShutdownDetector`, `com.apple.NSEventThread`, and a few of macOS's
  own dispatch workers.

Cut, each behind its reason:

- `--disable-features=EnableHangWatcher,EnableHangWatcherOnGpuProcess`: a thread in
  every process that wakes every 10 s to report hangs to crash reporting and metrics, and
  CEF has neither. The GPU watchdog (`GpuWatchdog`), which recovers a hung GPU, is
  separate and stays.
- `--disable-stack-profiler`: Chromium samples the main threads' stacks for its metrics,
  which CEF never sends.
- `--disable-features=WebUsbDeviceDetection`: a libusb hot-plug listener that offers a
  WebUSB device's landing page; Ermine turns WebUSB off.
- Ermine's own: one RPC thread instead of one plus two per connection, one thread per
  watched process instead of three, and a history thread that exits when idle.

Measured with `perf.py --ab`, 1.5.1 against the change, three rounds (load 1.9 to 6.0):
threads with 1 tab 128 → 109, with 2 tabs of 3 panes 154 → 135, with 10 tabs 264 → 234,
the browser process 53–55 → 44; processes and memory the same (7, 9 and 16 processes;
231, 549 MiB). Startup, the heavy page, idle CPU, the RPC round trip and every key row
stayed within the rounds' spread. The session's new-tab row read 23.6 against 28.6 ms;
a run of new tabs alone, four rounds of nine, 1.5.1, 1.5.1 with the three switches, and
the change interleaved, gave 28.9, 27.6 and 28.2 ms.

Measured and left:

- **The spare renderer** (`SpareRendererForSitePerProcess`): one process, 13 threads,
  25 MiB, all the time. Without it a new tab waited for a renderer to start: 125, 156 and
  238 ms against 21, 20 and 37 ms, round by round. It stays.
- **Thread pool sizes.** The browser's pool is set by `BrowserThreadPoolAdjustment`, a
  field-trial feature whose parameters are not documented; renderers size theirs from
  the core count (9 foreground workers on this 10-core machine) with no switch. Idle
  workers sleep without waking, so they are kept.
- **The audio service** runs out of process and sandboxed while sound plays; moving it
  into the browser process would trade that isolation for one process. It stays.
- **`ermine-extras`** is one process with one thread at idle (plus one watcher in the
  browser); `extras.enabled = false` removes it. It starts at the first `:jump`, `:pr` or
  `:term` and exits 10 minutes after the last, so a session that does not use them never
  has it.
- **`qt.chromium.process_model`.** With `process-per-site` the user's shape takes 8
  processes, 126 threads and 282 MiB instead of 9, 139 and 308 (the article: 8, 125 and
  270 MiB instead of 10, 148 and 325): tabs of one site share a renderer, so it pays when
  pages share sites, and one crash or heavy page then takes its same-site siblings with
  it. 1.7.0 makes `process-per-site` the default: memory and fewer processes are what
  Ermine is for, and a shared crash or a brief slowdown between busy same-site tabs is the
  smaller cost.

## Process model default (1.7.0)

`qt.chromium.process_model` became `process-per-site`. 1.7.0 against 1.6.0, release
bundles, `--ab --rounds 3 --only startup,session,latency` (load average 2.0 to 3.4): 10
tabs of two sites 597 to 361 MiB (renderers 326 to 97 MiB, 11 to 3 of them), 16 to 8
processes, 234 to 130 threads; 2 tabs of 3 panes 9 to 8 processes, 135 to 123 threads;
idle CPU of all processes 0.95 to 0.60%, 10 busy background tabs 2.0 to 0.8%; new tab 35
to 28 ms. One tab, startup and the key rows are unchanged; hints read 7.1 against 7.5 ms
and following 3.2 against 3.5 ms with overlapping rounds (the test pages are one site, so
they now share a renderer).

## Caret movement (1.7.1)

`perf.py` measures caret mode: `l`, `j`, `w`, `k` from the key to the drawn caret, and 20
`j` 30 ms apart (a held key). 1.7.1 against 1.7.0, `--ab --rounds 3 --only latency` (load
average 8 to 56, so rows within about 30% are noise; untouched rows such as the keyhint moved
by more): every caret move 0.6 to 1.0 ms to the next frame on both; the held `j` 0.4 against
1.6 ms from the last key to the last move, since 1.7.1 scrolls a line with each move where
1.7.0 scrolled once. On Wikipedia's Rust article (9,900 elements), 80 held `j`: 1.7.0
scrolled 7 times by up to 735 px, 1.7.1 34 times, mostly one line (21 to 26 px); key to frame
1 to 3 ms on both, no key lost.

## The pump watch (3.13.0)

3.13.0 pumps Chromium without being asked (`docs/dev/ARCHITECTURE.md`, "Pump scheduling").
Measured against 3.12.0 with `--ab --rounds 3 --only session --idle-secs 60`, both release
bundles built with `CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true` (so `ERMINE_TEST_KEY`
works) and run with `ERMINE_TEST_INVISIBLE=1` (no window on screen; 3.12.0 patched with the
same knob for the run) and `content.safety.lists = []`:

| Watch | idle CPU 10 tabs, main / all | idle CEF pumps | 3.12.0 in the same run |
|---|---|---|---|
| a safety pump every second, whatever waits | 0.70 / 0.93% | 10.0/s | 0.13 / 0.28%, 1.95/s |
| every second only while work waits, else every 30 s; 1 s timer | 0.23 / 0.42% | 1.75/s | 0.13 / 0.27%, 1.91/s (load 19 to 25 in the last round) |
| the same, timer every 5 s while nothing waits (shipped) | **0.17 / 0.27%** | **2.64/s** | 0.15 / 0.25%, 2.01/s |

A pump at idle runs Chromium's delayed tasks, which CEF never reports with a delay (the
log's breakdown, `ermine_perf`: "CEF asked N times (0 with a delay)"); they post work, CEF
asks for a pump, and the 1 s heartbeat runs about 30 pumps. A safety pump every second
therefore kept the heartbeat going about half the time. The rest of the session rows
(memory, threads, new tab, heavy page, busy tabs) moved within the runs' noise.

## Not done yet

- No key row is over its target any more. A new tab is: 33.7 ms (1.5.0) and 34.1 ms
  (after the hint work) to load end, interleaved, 3 rounds, load average 2 to 9.5, against
  a target of 25 ms; it was 20 to 29 ms in the 1.5.0 runs above.
