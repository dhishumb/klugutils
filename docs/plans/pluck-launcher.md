# Pluck launcher: sources, a root view, and `pluck menu`

## Goal

Turn the panel from a clipboard picker into a general dmenu-style picker
whose first source is the clipboard, so that other lists (apps,
commands, scripts, anything piped in from a shell) get the same search
field, list, keys and placement without a second app. This plan designs
the whole and builds phase one: the source abstraction, the root view
with drill-down, `pluck menu` reading lines from stdin, and a
Processes source that finds and kills running processes.

## Design

### Shape (agreed with the user 2026-10-27)

The panel has two levels. The **root** lists sources; Enter or `→`
drills into one, `←` or `Esc` comes back up. **Inside a source** the
list is that source's rows, and the tab strip appears only when the
source has sections (Clipboard keeps `TEXT · MEDIA · PINNED · SECRETS`;
a flat source shows no strip). The user's words: "tabs and subtabs",
drawn as a list plus a strip rather than two strips.

```
root                                 inside Clipboard (opened from root)
┌──────────────────────────────┐     ┌──────────────────────────────────────────┐
│ Search                       │     │ Search Clipboard   TEXT · MEDIA · PINNED · SECRETS
│ ▸ Clipboard                  │     │   ssh -t megabox …                       │
│ ▸ Processes                  │     │   Hello wold!                            │
│ ↵ open   ⌘, settings   esc   │     │ ↵ paste  ⌘p pin  ⌘s secret  ⌘n name  ← back  esc
└──────────────────────────────┘     └──────────────────────────────────────────┘
```

### Decisions

1. **Vocabulary: a *source* is a thing that gives rows for a query and
   acts on a picked row.** Trait `Source` in `src/sources/mod.rs`:
   `id`, `name`, `sections() -> &[&str]` (empty for flat), `rows(section,
   query) -> Vec<Row>`, `activate(&Row) -> Action`. `Action` is `Paste`
   (the clipboard's existing behaviour), `Pick(String)` (answer a
   pending `pluck menu`), `Drill(SourceId)` (root rows), `Nothing`.
   Reason: the panel code already does search → rows → Enter → action;
   naming that boundary is what lets phase two add Apps, Run and
   script sources without touching `app.rs` again. `Row` stays an enum
   in `app.rs` (`Item`, `Secret`, plus a new `Line { source, text,
   hint }`) because the row painter needs thumbnails, pin dots and slot
   badges that only the clipboard variants have.

2. **Clipboard is a source with four sections; its code moves, not its
   behaviour.** `src/sources/clipboard.rs` wraps today's `items()` and
   `Tab`; the ⌘ chords (`p s n 1–9 ⌫`) stay in `app.rs` but only fire
   while the clipboard source is open. Reason: the clipboard is the
   thing the user relies on daily, so phase one must not change what
   it does, only where it sits.

3. **Two ways in, so the fast path stays fast.** `⌃⇧v` (`toggle_hotkey`)
   and `pluck show` open straight into Clipboard with no "back" (as
   today). A new `menu_hotkey`, default `Ctrl+Shift+Space`, and the IPC
   `ShowMenu` open the root. The view remembers whether a source was
   reached from the root: `←`/`Esc` go up only then; otherwise `Esc`
   hides. Reason: the user opens the clipboard dozens of times a day;
   adding a level in front of it would be a regression.

4. **The breadcrumb is the search hint, the strip is per source.** At
   the root the hint is `Search`; inside a source it is `Search
   <name>`; the strip is drawn only when `sections()` is non-empty.
   Reason: at 640 pt the header cannot hold a breadcrumb and the
   four-tab strip beside the search field; the hint text is free space
   that already names the context.

5. **Root search spans sources.** With an empty query the root lists
   the sources. With a query it lists sources whose name matches, then
   up to 20 matching rows from each source (section 0), each rendered
   with the source name as a dim prefix; Enter acts on such a row
   directly. Reason: typing is faster than drilling, and this is what
   makes the root a launcher rather than a menu of menus.

6. **`pluck menu` is dmenu.** With piped stdin it sends the lines to
   the daemon (`Request::Menu { lines, prompt }`), the panel opens
   straight into a transient `Menu` source (`src/sources/menu.rs`),
   and the picked line is printed to stdout with a newline, exit 0;
   `Esc` answers `Cancelled`, exit 1 (dmenu's convention). With a
   terminal on stdin it opens the root (`ShowMenu`). `--prompt TEXT`
   sets the hint. The daemon answers the request only when the pick
   happens: the connection thread parks on a channel that the panel
   completes; a second `Menu` while one is pending cancels the first.
   The client sets no read timeout for this request (a person may take
   minutes). The lines are not stored, not pasted and never logged;
   the cap is the existing request-size limit. Reason: stdin-in,
   line-out is the whole dmenu contract, and it makes Pluck scriptable
   from day one; running the UI in the daemon reuses placement, focus
   capture and theming for free.

7. **Focus after a pick behaves like copy-without-paste.** On `Pick`
   and on cancel, the panel hides and hands focus back the way the
   "Paste on select off" path does. Reason: the shell that ran
   `pluck menu` is waiting on stdout and should be frontmost again.

8. **Window sizing on show covers the new views.** `rows_on_show` reads
   a static `VIEW` (root: number of sources; menu: number of lines;
   clipboard: as today) so the native show path sizes the window
   before the first frame, as 3.1.0 does for tabs.

9. **Config and Settings.** `menu_hotkey` joins `toggle_hotkey` and
   `copy_hotkey` (serde default, re-registered on reload, a field in
   Settings → Hotkeys). No other config.

10. **Processes is the first non-clipboard source (asked for by the
    user 2026-10-27).** `src/sources/processes.rs`, flat. Rows come from
    `ps -axo pid=,pcpu=,pmem=,comm= -U <uid>` run on show and every 2 s
    while the source is open: the user's own processes only, since
    killing anyone else's needs root. Each row shows the basename (an
    `.app` bundle's executable shows as the app name), then dim `pid`,
    `cpu%` and `mem%`; sorted by CPU descending so the hogs sit on top;
    the query matches name or pid. Enter sends `SIGTERM`, `⌘⌫` sends
    `SIGKILL`; the panel stays open and refreshes so several can go in
    a row, and the footer shows `sent TERM to 1234 Safari` for 2 s. A
    kill that fails (`EPERM`, gone already) is shown the same way. Pluck's
    own daemon is listed but a kill on it is refused with a hint to use
    `pluck daemon stop`. `Action` gains `Signal { pid, force }` and
    `Refresh` (stay open, rebuild rows). Reason: this is the kind of
    list the launcher exists for, it exercises a source that refreshes
    itself and acts without closing, and `ps` needs no new crate.

11. **Later phases, designed now so phase one does not box them in.**
    Phase two: an `Apps` source (bundles under `/Applications` and
    `~/Applications`, action = open) and a `Run` source from
    `~/.pluck/menu.toml` (`[[item]] label, command, keep_open`). Phase
    three: script sources, one executable per file under
    `~/.pluck/menu/`, called with the query, printing `label\tcommand`
    lines (rofi script mode), with folders as nested levels. Each is a
    `Source` impl plus a line in the root; none needs new UI.

## Files

- `src/sources/mod.rs` (new): `Source`, `Action`, `SourceId`, the
  registry (ordered list of sources, lookup by id).
- `src/sources/clipboard.rs` (new): the clipboard source; `Tab` and
  `items()` move here from `app.rs`.
- `src/sources/menu.rs` (new): the transient stdin source and the
  pending-pick channel.
- `src/sources/processes.rs` (new): `ps` parsing, refresh, signals.
- `src/app.rs`: `View` state (`Root`, `In { source, section, from_root
  }`), header hint and conditional strip, root rows, drill/back keys,
  `Action` execution, `Row::Line` painting, `rows_on_show` via `VIEW`.
- `src/ipc.rs`: `Request::ShowMenu`, `Request::Menu { lines, prompt }`,
  `Response::Pick(String)`, `Response::Cancelled`; the no-timeout read
  for `Menu`; request names and the round-trip test list.
- `src/cli.rs`: `pluck menu [--prompt TEXT]`, stdin detection, exit
  codes, usage rows, parse tests.
- `src/main.rs`: `Event::ShowMenu`, `menu_hotkey` registration and
  reload, dispatch of `Menu`.
- `src/config.rs`, `src/settings.rs`: `menu_hotkey`.
- `tests/cli_roundtrip.rs`: the ignored GUI test gains the menu cases.
- `README.md`, `docs/USER_GUIDE.md` (new "Launcher" and "`pluck menu`"
  sections, keybind tables), `docs/DEVELOPER.md` (module table, decision
  list), `CHANGELOG.md` (3.4.0), `Cargo.toml` (3.4.0),
  `scripts/install.sh` (first-run notes: the menu hotkey).

## Tests that must pass

- `cargo test --release`: every existing test, plus:
  - `sources::tests`: a `Menu` source built from `["alpha", "beta",
    "gamma"]` returns all three for an empty query, `["beta"]` for
    `"ET"` (case-insensitive substring), and `activate` on a row gives
    `Action::Pick("beta")`.
  - `sources::processes::tests`: parsing a fixture of `ps` output lines
    (including a command path with spaces and an `.app` bundle path)
    yields rows with the right pid, name, cpu and mem; rows sort by cpu
    descending; query `"42"` matches pid 42 and nothing else; the
    daemon's own pid maps to a refused kill.
  - `app::tests::root_rows`: with sources Clipboard, Processes and Menu,
    an empty query yields three `Drill` rows in registry order; query `"clip"`
    yields only Clipboard; query matching a clipboard text item yields
    that item prefixed by the source name.
  - `app::tests::hint_text`: root → `Search`; inside Clipboard →
    `Search Clipboard`; menu with prompt `Pick a host` → `Pick a host`.
  - `cli::tests`: `parse(["menu"])` → `Command::Menu { prompt: None }`;
    `parse(["menu", "--prompt", "x"])` → `Some("x")`; `parse(["menu",
    "extra"])` is a usage error.
  - `ipc::tests::round_trip` covers `ShowMenu`, `Menu`, `Pick`,
    `Cancelled`.
  - `config::tests`: a config.json without `menu_hotkey` loads with the
    default `Ctrl+Shift+Space`.
- `cargo test --release -- --ignored` (macOS GUI session, `PLUCK_HOME`
  scratch): after `Daemon::start`, a raw `Menu` request with two lines
  makes the log say `panel shown (menu, 2 rows)` within 2 s; a second
  raw `Menu` request makes the first connection receive `Cancelled`;
  `pluck show` afterwards logs `panel shown (clipboard, N rows)` with
  N equal to the stored item count, as before.
- `cargo build --release` with no warnings; `bash -n scripts/install.sh`.

## Measurement

- **Clipboard path unchanged.** Before and after, `pluck show` then the
  log's `ipc show` → `panel shown` gap, median of 10, must stay within
  the current ~10 ms; the row count and position lines must be the
  same for the same data.
- **Menu latency.** `printf 'a\nb\n' | pluck menu` → `panel shown
  (menu, 2 rows)` in under 100 ms, median of 10.
- **Contract.** `printf 'a\nb\n' | pluck menu` then `↓ ⏎` prints `b`
  and exits 0; `Esc` prints nothing and exits 1; the shell is frontmost
  again within 1 s of either.
- **Processes.** `sleep 1000 &` then ⌃⇧Space, enter Processes, type
  `sleep`, ⏎: the footer reports the TERM, the row is gone on the next
  refresh, and `jobs` in the shell shows it terminated. Kill on the
  daemon's own row is refused and the daemon keeps running.
- **Noise to hold constant.** Same daemon build (`pluck status` shows
  3.4.0), Accessibility granted (the footer path differs without it),
  the tiler (tatami) running as usual since the panel's floating-window
  subrole must still keep it out of tiling, no other app registered on
  `⌃⇧Space`, the same monitor under the cursor for every run.

## Builder brief

You are adding a launcher layer to Pluck, a Rust (egui/eframe 0.36)
clipboard manager at `~/source/rust/clippro/pluck`. Read
`docs/DEVELOPER.md` first (architecture, decisions, test commands), then
`src/app.rs` (the panel), `src/ipc.rs` (socket protocol), `src/cli.rs`,
`src/main.rs` (events, hotkeys). Version becomes 3.4.0.

Build exactly this, in order, committing after each step with a passing
`cargo test --release`:

1. **`src/sources/`.** Add `mod.rs` with `pub trait Source { fn id(&self)
   -> SourceId; fn name(&self) -> &str; fn sections(&self) -> &[&str];
   fn rows(&self, section: usize, query: &str) -> Vec<Row>; fn
   activate(&self, row: &Row) -> Action; }`, `enum Action { Paste,
   Pick(String), Drill(SourceId), Nothing }`, and a registry (a `Vec<Box<dyn
   Source>>` built at panel start; order: Clipboard, then Menu when one is
   pending). Move `Tab` and the body of `PluckApp::items` into
   `clipboard.rs` (sections `TEXT MEDIA PINNED SECRETS`, rows from the
   store snapshot exactly as now, `activate` → `Action::Paste`). Add
   `menu.rs`: `MenuSource { lines, prompt }` built from a pending
   request, flat, case-insensitive substring filter, `activate` →
   `Action::Pick(line)`; a module-level `Mutex<Option<Pending>>` where
   `Pending { lines, prompt, reply: Sender<Option<String>> }`. Add
   `processes.rs`: `ProcessSource` with a cached `Vec<Proc { pid, name,
   cpu, mem }>` rebuilt by `refresh()` from `ps -axo pid=,pcpu=,pmem=,
   comm= -U <uid>` (parse: pid, two floats, then the rest of the line is
   the command path, which may contain spaces; name = basename, or the
   `.app` name when the path contains `.app/`); rows sorted by cpu
   descending, filtered by name or pid substring; `activate` →
   `Action::Signal { pid, force: false }`, and `app.rs` maps `⌘⌫` on a
   process row to `force: true`. Sending uses `libc::kill` via
   `std::process::Command::new("kill")` with `-TERM`/`-KILL` (no new
   crate); the daemon's own pid returns a refusal message. Registry
   order: Clipboard, Processes, then Menu while one is pending.

2. **View state in `app.rs`.** Replace `tab: Tab` with `view: View`:
   `Root` or `In { source: SourceId, section: usize, from_root: bool }`.
   Keep the chord handling (`⌘p ⌘s ⌘n ⌘1–9 ⌘⌫`) but gate it on the
   clipboard source being open. Root rows: empty query → one
   `Row::Line` per source (`Action::Drill`); non-empty → matching source
   names, then up to 20 rows per source from section 0, prefixed with
   the source name in `pal.dim`. Keys: `Enter`/`→` on a `Drill` row
   enters the source with `from_root = true`; `←`, and `Esc` when
   `from_root`, return to Root; otherwise `Esc` hides. `Tab`/`⇧Tab`
   cycle sections only when the open source has any. Header: hint
   `Search` at root, `Search <name>` inside, the menu's prompt when set;
   draw the strip only when the open source has sections. Footer: `↵
   open` at root; the clipboard's current hints inside it; `↵ pick` in
   a menu; add `← back` whenever `from_root`. `Row::Line` paints the
   text like a text item without pin dot or badge. Size on show: a
   static `VIEW` replaces `TAB` so `rows_on_show` returns the root's
   source count, a menu's line count, or the clipboard section's rows.
   Log `panel shown (root, N rows)`, `(clipboard, N rows)`, `(menu, N
   rows)`, `(processes, N rows)`. While the Processes source is open,
   call `refresh()` on entry and every 2 s (request a repaint after 2 s),
   keep the selection on the same pid across refreshes when it is still
   there, and show the last signal result in the footer for 2 s. `Action::
   Signal` sends, records the result text, and triggers a refresh
   without hiding; `Action::Refresh` just rebuilds rows.

3. **Events and hotkeys.** `Event::ShowMenu` opens Root (if visible,
   switches to Root). `config.menu_hotkey` (default `Ctrl+Shift+Space`)
   registers next to `toggle_hotkey`, is part of `hotkeys_changed` on
   reload, and gets a row in Settings → Hotkeys with the same validation
   as the others. `Event::Menu` (from IPC) stores the `Pending`, then
   shows the panel directly into the Menu source with `from_root =
   false`. On `Action::Pick(s)` send `Some(s)`, hide, hand focus back
   like the copy-only path; on hide for any other reason while a menu is
   pending (Esc, click outside, toggle) send `None`. A new `Menu` request
   while one is pending sends `None` to the old one first.

4. **IPC and CLI.** `Request::ShowMenu` → `dispatch_external(Event::
   ShowMenu)`. `Request::Menu { lines: Vec<String>, prompt:
   Option<String> }`: the connection thread creates the channel, hands
   `Pending` to the UI via `Event::Menu`, then blocks on the receiver
   and answers `Response::Pick(line)` or `Response::Cancelled`. Give that
   connection no read/write timeout on the daemon side and no read
   timeout on the client side (`request_timeout` with `None` → add an
   `Option<Duration>` form). `pluck menu [--prompt TEXT]`: if stdin is a
   terminal, send `ShowMenu` and exit 0; else read stdin, split on
   `\n`, drop a trailing empty line, keep other empty lines, send
   `Menu`, print the pick plus `\n` and exit 0, or exit 1 on
   `Cancelled`, 2 on any error. Reject more lines than fit the existing
   request-size cap with a clear message. Add the usage rows and parse
   tests. Never log the lines.

5. **Tests.** Add the unit tests listed under "Tests that must pass"
   and extend the ignored GUI test with the raw-socket menu cases
   (`raw_request` helper exists; you will need a variant that keeps the
   connection open while sending a second request from another
   thread).

6. **Docs and release.** `CHANGELOG.md` 3.4.0 entry (launcher root,
   `pluck menu`, Processes, `menu_hotkey`); `README.md` feature bullet, keybind
   table, CLI table; `docs/USER_GUIDE.md` sections "The launcher",
   "Processes" and "`pluck menu`", keybind tables; `docs/DEVELOPER.md` module table
   (`sources/`), decision list; `scripts/install.sh` first-run notes;
   `Cargo.toml` 3.4.0. Then `./scripts/bundle-app.sh --install` and
   `pluck daemon restart`, screenshot the root and a menu, and run the
   measurements above. Commit and push `origin/main` as the last step.

Constraints: do not change what `⌃⇧v`, `pluck show`, the slot hotkeys,
`⌃⇧c` or any clipboard action does; keep the panel at its current
size bands; no new crates unless a stdin-terminal check needs one
(`std::io::IsTerminal` is enough); no secrets in menu rows or logs.
