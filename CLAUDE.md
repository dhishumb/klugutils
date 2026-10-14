# issei — agent instructions

issei (一斉, "all at once") is a single-binary ratatui tool: one SQLite
store for every project's local/dev/qa/prod env values, plus a launcher
that brings a selected set of apps up together or not at all.

The design is in `~/.claude/plans/so-at-work-we-snoopy-clarke.md` (the
approved plan); this file is the short contract for anyone editing the
code.

## Check loop

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

Every change leaves this green. CI runs the same on macOS and Ubuntu.

## Architecture

- `src/tui/{app,event,overlay,text,theme,widgets}` are **vendored from
  sono-tui** (`~/source/rust/audio/crates/sono-tui`, MIT). Local edits are
  marked `issei addition`; keep them small so upstream fixes can be
  re-copied.
- The UI loop is sync and single-threaded. Engines (tokio tasks, the
  launch supervisor, detection) reach the UI **only** through
  `UiSender<Msg>`; never share an `Arc<Mutex<State>>` with a view.
- Nothing may write to stdout/stderr while the alternate screen is up.
  Log through `tracing`; `TuiLogLayer` routes it to the Logs view.
- Views never block: disk, network, child processes belong in an engine
  that posts a `Msg` back.
- Keys: plain keys and function keys only. No Alt/Ctrl chords except
  Ctrl-C (zellij and AeroSpace own them).
- The store is one SQLite file (`db/`). `.env` text is import/export
  only (`envfile`); values never go to the log.
- issei is standalone: borrow code from kludge/sono by **copying**, never
  by path dependency.

## Conventions

- Edition 2024, `rustfmt.toml` style edition 2024.
- `main.rs` stays thin; modules by concern (see `src/lib.rs`).
- Add dependencies only when needed; prefer what is already in the tree.
- Secrets: env files are 0600 in a 0700 dir; masked in the grid; never
  logged; never written into `launch.json` unless the user opts in.
