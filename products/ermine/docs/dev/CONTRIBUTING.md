# Contributing

Ermine shares its conventions with its siblings plyterm and kludge: local builds, local
gates, one version number, and a CHANGELOG written for the user. The repository is
private (`dhishumb/ermine`); contributors build from source on their own machines.

## Before you send a change

Run the gates ([TESTING.md](TESTING.md)); none of them runs anywhere else:

```sh
cargo fmt --check
cargo clippy -p ermine-core -p ermine-rpc -p ermine-cli -p xtask --all-targets -- -D warnings
cargo clippy --workspace --all-targets      # no new warnings in what you touched
cargo test -p ermine-core
cargo test -p ermine-app -p ermine-rpc
python3 -I tools/check-interfaces.py          # must print "... match the code" and exit 0
```

For a change to the browser itself, also run the app (scripted, [TESTING.md](TESTING.md#driving-the-real-app))
and, when it touches anything the smoke test covers or could break on Linux, `tests/smoke.sh`
on a Linux box, once normally and once with `VK_DRIVER_FILES=/nonexistent`.

## Commits

Subjects are `scope: lowercase summary`, without a trailing period. The scope names the
part of the code: `core:`, `shell:`, `ui:`, `hints:`, `linux:`, `mac:`, `auth:`, `sdks:`,
`tools:`, `tests:`, `docs:`, and `release:` for release commits. The body says **why**:
what was wrong or missing, and why this is the fix. From the history:

```
tests: wait for a pane width to settle before using it

CI read the master's 658 px as the new stack pane's width right after :pane-new (the
renderer learns a pane's size after the resize), and every later width check in the
block compared against it: :pane-focus left and :pane-move 2 failed on 0.31.0. The
widths that later checks compare against are now read once two reads a second apart
agree, and :pane-move 2 waits for the tab count.
```

```
shell: :close closes the current window, not the app
core: remove the names deprecated for 1.0.0, keep only their messages
hints: target pane, bound to ;p
```

Commit and push only when the change is ready; release commits follow
[`docs/RELEASING.md`](../RELEASING.md) exactly.

## Versions and the CHANGELOG

**Every change ships as a version bump.** `[workspace.package].version` in the root
`Cargo.toml` is the single source of truth: every crate inherits it, `ermine --version`
prints it, and `scripts/release.sh` refuses to publish a bundle that reports anything
else. Size the bump by the largest change in the release:

- **patch**: bug fixes, docs, refactors with no user-facing change;
- **minor**: new commands, bindings, settings (with defaults that keep the old
  behaviour), SSO mechanisms, RPC methods or events, SDK methods;
- **major**: anything that breaks what [`docs/INTERFACES.md`](../INTERFACES.md) promises
  (see below).

**Each user-visible change gets a `CHANGELOG.md` `[Unreleased]` entry in the same
commit.** The release moves the entries into a dated section. Entries go under
`### Added`, `### Changed`, `### Fixed` or `### Known limitations` (and a release with
breaks has `### Upgrading` and `### Removed`). Write for the user, not about the code:
what was wrong, what changed, why. A fix leads with the symptom in bold. From
`CHANGELOG.md`:

> - **⌘x, ⌘c, ⌘v, ⌘a, ⌘z and ⌘⇧z did nothing in text fields on macOS, and ⌘c did not copy
>   a page selection.** Cocoa sends these through an Edit menu, which Ermine does not have,
>   so the page never got them. An edit chord no binding takes now runs the matching edit
>   command (cut, copy, paste, select all, undo, redo) in the focused pane. Linux was not
>   affected: Ctrl+x/c/v work as before.

> - **`ermine --check-config`** reads `config.toml` and `autoconfig.toml` without starting
>   the browser and lists what Ermine would warn about at startup, [...] It exits 0 when it
>   lists nothing. Your config on another machine is the one nobody has checked against
>   1.0.0's removals; this makes that a one-line check.

> - A config change re-laid out only the focused window, so other windows kept a stale
>   layout until they were focused. Every window is laid out again now.

Name the setting, command or key the user would look for, say what they see now, and say
why when the reason is not obvious. Internal-only changes (a refactor, a test) need no
entry.

## The 1.0 interface freeze

[`docs/INTERFACES.md`](../INTERFACES.md) lists what Ermine keeps stable from 1.0.0 on:
the home directory's files, `config.toml`'s format and Ermine's own settings, command
names and flags, the RPC protocol (all of [`docs/RPC.md`](../RPC.md)), `ermine-cli`, the
`ermine` command line and environment, and the `ermine://` page names. Anything not
listed, and everything under its "Not promised", may change in any release.

- A **minor** release may add to these interfaces (new commands, settings, methods,
  optional parameters, result fields, event types). Clients must ignore what they do not
  know.
- A **break** (removing or renaming any of them, or changing what one means) is made only
  in a **major** release, and its CHANGELOG section has an `Upgrading` part that names
  every broken interface and says what to do. An incompatible RPC change also bumps
  `PROTOCOL_VERSION` (`crates/ermine-rpc/src/lib.rs` and both SDKs).
- Any change to the list itself is called out in the CHANGELOG.

`tools/check-interfaces.py` keeps the documents honest. It reads the code (with a small
Rust tokenizer, standard-library Python only) and compares it with `docs/INTERFACES.md`
and `docs/RPC.md` in both directions: Ermine's settings (`EXTRA` in
`tools/gen-settings.py`) against the settings table; commands and flags; RPC methods
(the `match req.method.as_str()` in `shell/rpc.rs`), events (the literal first argument
of every `rpc_emit`) and the requests the browser sends; `ermine-cli`'s subcommands; the
environment variables the code reads; the "Removed in 1.0.0" table against `REMOVED`;
the `ermine://` pages against `render_page`'s `match head`; the refused values; and
`ermine`'s own flags. Exit 0 means docs and code agree, 1 lists the differences, 2 means
the audit itself lost an anchor (a file, a section or a `match` moved) and needs updating.
`--verbose` prints what it found.

Ermine's own commands and arguments in `crates/ermine-core/src/commands.rs` sit between
markers:

```rust
// Ermine-only: keyboard access to the text field of an open menu or dropdown (`gI`).
r.register(CommandSpec::new(
    "focus-input",
    "Focus the first text field of the topmost open dialog, ...",
));
// Ermine-only end.
```

Everything outside the regions is qutebrowser's. The audit requires that
`docs/INTERFACES.md` names every Ermine-only command and flag; regions do not nest, and
an Ermine-only flag on a qutebrowser command (`open --pane`) gets its own region inside
that command's builder chain.

## Porting from qutebrowser

`ermine-core` is a port of qutebrowser's GPL code, so Ermine is **GPL-3.0-or-later**
(`[workspace.package].license`), unlike the MIT siblings. Do not relicense, and do not
copy code from projects with incompatible licenses.

When you port a module or a behaviour:

- **Bring the tests along.** A port without qutebrowser's tests for it is half a port;
  translate them into the module's `#[cfg(test)] mod tests`, then add Ermine's own.
- **Keep qutebrowser's names and semantics** for anything a qutebrowser user would type:
  command names, flags, setting names and types, defaults (Ermine's few deliberate changes
  are `OVERRIDES` in `tools/gen-settings.py`). A qutebrowser config translated to TOML
  should load.
- **Descriptions say "Ermine"** where qutebrowser's say "qutebrowser" for the running
  app. `commands.rs` has no generator any more and is edited directly, so write
  "Ermine" there yourself; `commands::tests::descriptions_say_ermine` checks every
  command and setting description, with the exceptions in `QUTEBROWSER_ALLOWED` (where
  the text really means qutebrowser, e.g. `bookmark-import qutebrowser`).
- **Settings are generated.** `crates/ermine-core/src/settings.rs` comes from
  qutebrowser's `qutebrowser/config/configdata.yml` through `tools/gen-settings.py`, which
  rewrites "qutebrowser" to "Ermine" in descriptions (with `DESC_FIXES` for the cases a
  plain replacement gets wrong), appends Ermine's own settings (`EXTRA`) and pipes the
  result through rustfmt, so a regenerated file passes `cargo fmt --check`. The script
  writes to stdout:

  ```sh
  uv run --no-project --with pyyaml python -I tools/gen-settings.py path/to/configdata.yml \
      > crates/ermine-core/src/settings.rs
  ```

  Review the diff: it should contain only the change you meant. Enum-like types that
  qutebrowser defines in Python (`Position`, `NewTabPosition`, ...) get their allowed
  values from `ENUMS` in the generator.
- **Default bindings** live in `crates/ermine-core/src/defaults.rs`: `DEFAULT_BINDINGS`
  (qutebrowser's, plus Ermine's own such as `;p`, `gI`, `gM`, `<Space>?`; mark new ones
  with an `// Ermine:` comment as the newer ones are) and `PANE_CHORDS`. Its header says
  "generated", but there is no generator in the repository; edit it directly.

## Code style

- `cargo fmt` (default rustfmt settings; there is no `rustfmt.toml`) and clippy: clean
  with `-D warnings` for the core, the RPC crate, the CLI and xtask; no new warnings in
  `ermine-app`, which has lints from clippy 1.98 that predate it
  ([TESTING.md](TESTING.md)).
- **Match the surrounding code.** Read the file you change first: its naming, how it
  splits work between the core and the shell, how dense its comments are.
- **Comments explain why.** Most functions have a doc comment saying what they do and
  under which rule; a non-obvious line gets a comment with the reason, often the bug that
  taught it ("Returning 0 would make CEF `performClose:` our top-level window"). Do not
  narrate what the code plainly does.
- **Keep the core pure.** `ermine-core` touches no files, sockets, windows or web views
  and depends only on `tracing`, `toml`, `serde_json` and `url`. Decisions that can be
  tested without a browser belong there, with tests; the shell turns their results into
  CEF calls.
- **Respect the threading rules** ([ARCHITECTURE.md](ARCHITECTURE.md#threads)): only the
  main thread touches the `Shell`; other threads use `call_on_main`; CEF callbacks that may
  re-enter use `shell_call`; never pump CEF inside a shell borrow; never round-trip a mode
  change through the event queue.
- `unsafe` blocks get a `// SAFETY:` comment saying why they are sound.
- New dependencies need a reason; the app already carries CEF, winit, egui and wgpu.

## Releasing

Releases are cut by the maintainer, locally, following
[`docs/RELEASING.md`](../RELEASING.md): bump the version, move the CHANGELOG entries, run
the interface audit, commit `release: vX.Y.Z — summary`, tag, `gh release create` with the
CHANGELOG section as notes, and `scripts/release.sh --upload` on macOS and on `megabox`.
