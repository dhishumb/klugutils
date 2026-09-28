# Editor diet

## Goal

An open buffer should cost memory proportional to the screen, not the
file; a detached session should shed its caches; the server should not
run background sampling nobody is looking at. Targets: an open
10k-line file adds ≤ 3 MB beyond its text; a server with one attached
session and one open file stays ≤ 14 threads; keystroke → frame p99
≤ 5 ms on that file; idle draws nothing (already true).

## Design

- **Syntax cache keeps checkpoints, not spans.** `SyntaxCache` stores
  `(ParseState, HighlightState)` every 32 rows plus the row hashes, and
  materialises spans only for the requested window (visible rows ± one
  screen). A scroll outside the window re-parses from the nearest
  checkpoint (≈1 ms / 100 rows). `syntax_parses()` keeps counting
  parses; a new `syntax_span_rows()` reports how many rows currently
  hold spans and must be ≤ 3× the window.
  *Why:* today spans are kept for every row from 0 to the furthest
  scrolled row — most of the ~14 MB an open 6k-line file costs.
- **Bracket, fold and screen-map caches are bounded** to the same
  window (bracket depth needs prefix state — keep its per-row state as
  a compact `u8`/`u16` vector, not per-row hit lists).
- **Detached sessions shed caches.** After `[editor] detached_shed_minutes`
  (default 5) without a client, each buffer drops its syntax spans,
  bracket hits, screen map and fold ranges (text and cursor stay); they
  rebuild on reattach. Also drop the session's `Picker` and any search
  modal state.
- **Text storage stays edtui's `Vec<Vec<char>>`** for this change
  (4 B/char). Measure it; if a 10k-line file exceeds the 3 MB target on
  text alone, note it — replacing it is an edtui-level change for a
  later plan.
- **SysMonitor samples on demand.** It runs its `refresh_processes`
  loop only while a `~` popup is open in any session (ref-counted
  "watchers"), plus one refresh on open; the chat `!ps`-style readers
  call `refresh_now()`. No timer when nobody watches.
- **LSP servers idle out.** A `(lang, root)` server with no open docs
  for `[lsp] idle_shutdown_minutes` (default 10) is shut down and
  restarted on the next open. Docs still open keep it alive.
- **Thread audit.** Enumerate every thread the server creates at start
  and per session (`ps -M`); name them all (`kludge-…`) so the next
  measurement is readable; remove any per-session thread that can be a
  task on the shared runtime.

## Files

- `crates/kludge-buffer/src/syntax.rs` (windowed spans, checkpoint
  store, `syntax_span_rows`), `decorations.rs` (bounded bracket/fold/
  screen-map state), `buffer.rs` (`shed_caches()`).
- `crates/kludge-tab-editor/src/lib.rs` (`shed` on detach signal,
  `[editor] detached_shed_minutes`), `crates/kludge-tab-api/src/lib.rs`
  (`Tab::detached_for(Duration)` hook or an `App`-level call).
- `crates/kludge-core/src/sysmon.rs` (watchers + on-demand), `app.rs`
  (detach timer, shed call, watcher ref-count), `server/session.rs`.
- `crates/kludge-lsp/src/lib.rs`, `server.rs` (idle shutdown).
- `crates/kludge-config/src/lib.rs` (two keys), docs, CLAUDE.md files.

## Tests that must pass

1. Open a 10k-line Rust file, scroll to the end: `syntax_span_rows()`
   ≤ 3× the viewport; render output identical to the unbounded cache
   (snapshot at three scroll positions).
2. Jump `G` then `gg`: parses come from checkpoints (≤ 32 rows parsed
   per jump after the first pass).
3. `shed_caches()` drops spans/hits/map/folds; the next render rebuilds
   them and matches the pre-shed frame; text and cursor unchanged.
4. A session detached for the configured interval sheds; reattach
   rebuilds; an attached session never sheds.
5. SysMonitor: no refresh runs with zero watchers over 5 s; opening
   `~` starts them; closing stops them; two sessions' popups ref-count.
6. LSP idle shutdown: a server with no docs for the interval is
   stopped; opening a doc restarts it; a server with an open doc stays.
7. Thread audit test: with one attached session and one open file
   (LSP disabled), the server process has ≤ 14 threads (read `ps -M`
   or `/proc`-equivalent via `libproc`), all named `kludge-…` or tokio.
8. Latency probe (`#[ignore]`, release): key → frame p99 ≤ 5 ms on the
   10k-line file.

## Measurement

`--release`, isolated daemon, `[explorer] image_protocol = "halfblocks"`,
embeddings disabled: RSS / footprint / threads at (a) server start,
(b) one attached session, (c) 10k-line file open and scrolled to end,
(d) detached 6 min, (e) reattached. Compare with v3.6.0 numbers from
the same script. Report per-buffer bytes = (c) − (b).
