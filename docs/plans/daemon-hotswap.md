# Daemon hot-swap: plyd survives its own upgrade

Status: design, 2026-10-07. Not started.

## Goal

An install that changes `plyd` ends every shell, because plyd owns the
PTYs and the only way to run new daemon code today is to stop the old
process. This change lets the running plyd replace its own code in
place — same pid, same PTY file descriptors, same child processes — so
a daemon upgrade is invisible to the shells and programs inside the
panes. The installer and the palette's `upgrade` command use it; the
cold `restart now` stays as the fallback.

## Design

**Exec in place, not a sibling process.** The old daemon `execv`s the
new binary itself rather than spawning it. Reason: the children are
*this* pid's children; a sibling could inherit the PTY master fds but
could never `waitpid` the shells (exit codes would be lost, and the
shells would be orphaned to launchd when the old pid died). Exec keeps
the pid, so parentage, process groups and `tcgetpgrp`-based cwd lookup
all keep working. File descriptors survive exec when `FD_CLOEXEC` is
cleared; threads, locks and the tokio runtime do not, and nothing in
them needs to.

**The listening socket crosses the exec too.** The old process clears
`FD_CLOEXEC` on the `UnixListener` fd and hands the number over; the
new image wraps it with `UnixListener::from_raw_fd`. Reason: clients
that connect during the swap queue in the kernel backlog instead of
failing. A failed connect is what makes `ply` spawn a second daemon
(`ensure_connection`), and two daemons on one state file is the worst
outcome available. No socket unlink, no re-bind, no window.

**What crosses: a handoff manifest, not the Term.** Written to
`$XDG_RUNTIME_DIR/ply/handoff` (mode 0600) by the old image, deleted by
the new one after adoption. postcard, with a magic prefix
(`PLYHOF\x01`, the `REPLAY_MAGIC` precedent) and `take_from_bytes` with
an empty-remainder check (the `decode_layout` precedent). Contents:

- `version: String` of the writer (for logging; the new image must
  accept any writer, the format is append-only like the protocol).
- `listen_fd: i32`.
- `next_pane_id: u64` so ids keep increasing.
- per session: `name`, and per pane: `id`, `master_fd`, `child_pid`,
  `rows`, `cols`, `screen: Vec<u8>` (a `Term::dump_state`, the
  live-terminal reproduction — this program is still running, so this
  is the right dump, not `dump_scrollback`), `history: Vec<u8>`
  (`dump_scrollback(REPLAY_MAX_HISTORY_ROWS)` so scrollback survives),
  `seq: u64`.

The layout itself is not in the manifest: `persist_all` runs first and
the new image reads layouts from redb as it does at any start. The
difference from `recreate_from_saved` is that pane ids are *kept* and
`Pane::adopt` attaches to an existing fd instead of spawning a shell.
Reason: redb is already the source of truth for layouts, and the
restore code already knows how to rebuild trees from a snapshot;
remapping ids on a hot-swap would make every attached client's pane
ids go stale for no reason.

**Adopted panes use the `portable_pty` traits, so `Pane` doesn't
change shape.** portable-pty 0.9 can't build a master from an fd and
can't build a `Child` from a pid, but both are public traits. New
module `pty_adopt.rs`: `AdoptedMaster` (owns the fd; `resize` is
`ioctl(TIOCSWINSZ)`, `take_writer`/`try_clone_reader` are `dup`s
wrapped in `File`, `process_group_leader` is `tcgetpgrp`, `as_raw_fd`
is the fd) and `AdoptedChild` (owns the pid; `try_wait`/`wait` are
`waitpid`, `kill` is `kill(pid, SIGHUP)`, `process_id` is the pid).
Reason: `Pane` holds `Box<dyn MasterPty + Send>` and `Box<dyn Child +
Send + Sync>` already; the reader thread, `resize`, `cwd`, `kill`,
`write_input` all keep working unchanged on adopted panes. If a trait
method can't be implemented sensibly for an adopted handle, the
builder returns an `io::Error` from it rather than widening `Pane`.

**The daemon only ever execs its own path.** `std::env::current_exe()`
at startup (macOS resolves it through `_NSGetExecutablePath`, which is
the launch path, so it still names the file after the installer
replaces it). The daemon records the sha256 of that file at startup;
"an upgrade is available" means the file's hash now differs. Reason:
the alternative — letting a client say which binary to exec — would be
an fd/path from a peer and a change to `Hello`, the one message that
must decode on every version. `PLYD_EXEC_PATH` env overrides the path
for tests only.

**Three triggers, one code path (`Mux::hot_swap`).**

1. `SIGUSR1` — what the installer sends. Version-independent, needs no
   socket connection and so no handshake. Swaps even if the on-disk
   binary is unchanged (a plain in-place restart; useful, and the
   simplest test).
2. `ClientMsg::UpgradeDaemon` — appended to `ClientMsg`,
   `PROTOCOL_VERSION` 12 → 13 in the same commit. The palette
   `upgrade` command sends it. The daemon replies `Error("plyd is
   already current")` when the on-disk hash matches, otherwise swaps.
3. The version handshake. Today a same-protocol, different-version
   `Hello` makes the daemon persist and `exit(0)` so the client can
   spawn its own plyd. New rule: if the on-disk binary differs from
   the running image, reply `VersionMismatch` and hot-swap instead;
   the client reconnects (the GUI already loops once on
   `VersionMismatch`; it must now wait for a successful handshake, not
   for the daemon pid to exit, since the pid stays). If the on-disk
   binary is unchanged — a `cargo run` client from somewhere else,
   nothing was installed — keep today's persist-and-exit, so the dev
   workflow of "my ply spawns my plyd" is untouched.

**Preflight before exec, and never half-swap.** Before `execv`: run
`<path> --version` as a child and require exit 0 with output starting
`plyd ` (catches a truncated or foreign file); `persist_all`; build the
manifest with every pane's term lock held one at a time; clear
`FD_CLOEXEC`; write the manifest; `execv`. If `execv` returns, restore
`FD_CLOEXEC`, remove the manifest, log at `error`, and keep serving —
nothing was lost. If the new image fails to adopt one pane (fd gone,
pid gone), it logs that pane, publishes `PaneExit` for it, and adopts
the rest; one bad pane must not take the session down. Known gap: a
chunk `read()` from a PTY but not yet fed when exec happens is lost
from the daemon's screen (the program's next repaint heals it). The
window is microseconds and not worth a stop-the-reader protocol.

**Clients reconnect; the stream work makes it clean.** The old image's
connection tasks die with it, so every attached client sees EOF. The
GUI must treat EOF from the daemon as "reconnect and re-attach to the
same session", with a short retry (connect blocks in the backlog, so
`ensure_connection` will not spawn a second daemon). Re-attach gets
`PaneResized + PaneReplay` per pane as any attach does; the per-pane
`seq` restarts at 0 in the new image, and the floor logic in
`pump_events` is per connection, so nothing is double-applied. Pane
ids are unchanged, so the GUI's replicas, names and selection survive.

**Installer.** The `plyd changed` case gains a branch. The installer
records the installed plyd's version in `~/.local/bin/.plyd.version`
(from `plyd --version` of the build). If the running daemon's version
(read from that sidecar *before* overwriting it) is at or above the
release that ships this change, it installs, sends `SIGUSR1` to the
daemon, waits for the manifest file to disappear (up to 15 s), then
relaunches the window as in the unchanged case. Otherwise — a daemon
older than this feature, which `SIGUSR1` would kill — it keeps today's
behaviour: install, restart nothing, print the `restart now` notice.
That one cold restart is unavoidable and happens exactly once.

**Out of scope.** Swapping `ply-ai` sidecars (they are pane commands,
new panes pick up the new binary). Linux: the design is POSIX and
should work, but only macOS is verified here. Windows: not supported.

## Files

- `crates/ply-daemon/src/handoff.rs` (new): manifest types, encode /
  decode with magic + empty-remainder check, `write`, `read_and_remove`.
- `crates/ply-daemon/src/pty_adopt.rs` (new): `AdoptedMaster`,
  `AdoptedChild`, `clear_cloexec` / `set_cloexec` helpers.
- `crates/ply-daemon/src/mux.rs`: `Pane::adopt`, `Pane::handoff_entry`
  (dump + fds under the term lock), `Mux::hot_swap`,
  `Mux::adopt_from_manifest`, record of own-binary hash + path.
- `crates/ply-daemon/src/main.rs`: `--adopt` startup path (skip the
  already-running probe, listener from fd), `SIGUSR1` handler,
  exec-path/hash capture.
- `crates/ply-daemon/src/connection.rs`: `UpgradeDaemon` handler; the
  handshake rule.
- `crates/ply-protocol/src/lib.rs`: `ClientMsg::UpgradeDaemon`
  appended; `PROTOCOL_VERSION = 13`; doc comment history line.
- `crates/ply-gui/src/client.rs`: reconnect-and-reattach on EOF;
  handshake retry waits for a good `Hello`, not for daemon exit.
- `crates/ply-gui/src/app.rs`: `Action::Upgrade` sends
  `UpgradeDaemon`; help chip.
- `crates/ply-palette/src/lib.rs`: `upgrade` command (appended
  variant), reference line, parse test.
- `scripts/install.sh`: `.plyd.version` sidecar; the hot-swap branch
  of `relaunch_running_app`.
- `crates/ply-daemon/tests/hotswap.rs` (new).
- `docs/ARCHITECTURE.md` (a "Daemon upgrade" subsection),
  `docs/UPGRADING.md`, `CLAUDE.md` (the install bullet; add a lock /
  exec rule), `CHANGELOG.md`.

## Tests that must pass

Integration (`crates/ply-daemon/tests/hotswap.rs`, each with its own
`/tmp/p{pid}hs*` dir, `XDG_RUNTIME_DIR` + `PLY_STATE_DIR` set,
`child.kill()` + dir removal at the end, conditions waited on, never
slept for):

1. `sigusr1_swap_keeps_the_shell`: attach, send
   `printf 'PLY%s\n' BEFORE`, wait for `PLYBEFORE` in output; `kill
   -USR1` the daemon; wait until a fresh connect + `Hello` succeeds;
   assert the daemon pid is unchanged (`Child::id()`), the manifest
   file is gone, attach to the same session returns the *same* pane
   id; send `printf 'PLY%s\n' AFTER` and see `PLYAFTER`; the replay
   that came with the re-attach contains `PLYBEFORE` (history
   crossed). Also assert the shell's pid (from `/dev/tty`-free means:
   `printf 'PLY%s\n' $$` before and after) is identical.
2. `client_msg_upgrade_swaps_when_binary_changed`: copy
   `target/debug/plyd` to `<tmp>/plyd2`, append one byte of padding to
   a *copy* used only for the hash check — simpler: set
   `PLYD_EXEC_PATH=<tmp>/plyd2` and touch a different hash by copying
   the binary and appending a trailing NUL (Mach-O ignores trailing
   bytes; if it refuses to exec, use a wrapper script `#!/bin/sh exec
   real "$@"` instead). Send `UpgradeDaemon`; same assertions as (1).
   With the hash unchanged, the reply is `Error` and the pid, shells
   and attach all continue.
3. `handshake_mismatch_swaps_instead_of_exiting`: with
   `PLYD_EXEC_PATH` pointing at a differing copy, send `Hello` with a
   different version string; expect `VersionMismatch`, then a
   successful `Hello` on the next connect, pid unchanged, shell alive.
   With `PLYD_EXEC_PATH` unset (or equal hash), expect today's
   behaviour: daemon exits.
4. `bad_exec_target_is_harmless`: `PLYD_EXEC_PATH` → a non-executable
   file. `UpgradeDaemon` gets `Error(..)`, daemon keeps serving, shell
   alive, no manifest left behind, `FD_CLOEXEC` restored (check via
   `lsof -p` is flaky; instead assert a *second* successful swap to a
   good path still works afterwards).
5. `adoption_survives_one_dead_pane`: two panes; `kill -9` one shell
   mid-swap (send `UpgradeDaemon`, immediately `kill` the pid printed
   by that pane earlier); the other pane answers after the swap and
   the dead one yields `PaneExit`.
6. `concurrent_clients_reconnect`: two attached clients; swap; both
   get EOF, both reconnect and attach without either triggering a
   spawn (assert exactly one `plyd` with that `XDG_RUNTIME_DIR`).

Unit:

7. `handoff::tests`: encode/decode roundtrip; rejects missing magic;
   rejects trailing bytes; a manifest from a struct with one extra
   trailing field still decodes (append-only).
8. `pty_adopt::tests`: open a real pty pair with `libc::openpty`, spawn
   `/bin/sh -c 'stty size; exit 3'` on the slave, wrap the master in
   `AdoptedMaster` and the pid in `AdoptedChild`; `resize(30, 100)`
   then read `30 100`; `wait()` returns exit code 3.
9. `ply-term`: feed a script that enters the alt screen, sets a scroll
   region, moves the cursor, sets SGR state; `dump_state` into a fresh
   `Term`; `dump_state` of both must be byte-identical (exists in some
   form for the attach path — reuse or extend it).
10. `ply-palette`: `upgrade` parses, `upgrade now` is unknown.
11. Everything existing (`cargo test --workspace --no-fail-fast`),
    with `PROTOCOL_VERSION` at 13 in every daemon test's `Hello`.

Each new test must be shown red once by sabotaging the thing it guards
(skip the `FD_CLOEXEC` clear for 1; return the wrong hash for 2; skip
`waitpid` on adopt for 5).

## Measurement

Success is shown on the user's machine with real work open:

1. Open two tabs: one with `vim` on a scratch file (unsaved edit), one
   with `printf 'PLY%s\n' $$` run and a long `seq 1 5000` scrolled.
   Note `pgrep -x plyd`.
2. Make a trivial daemon change (a log line), run
   `PLY_SKIP_MACAPP=1 ./scripts/install.sh --upgrade`.
3. Expect: installer prints the hot-swap line, the window relaunches,
   `pgrep -x plyd` is the same pid, vim is still open with its edit,
   `$$` in the second tab prints the same pid as before, scrolling up
   still shows the `seq` output, and `plyd --version` of the installed
   file matches `ps` start time unchanged + the new log line appears
   in the daemon's log on the next action. Time from install to a
   usable window: under 3 s.
4. Then an `upgrade` from the palette with nothing installed must say
   "already current" and change nothing.

Noise to control: exactly one `plyd` running (no leaked `cargo test`
daemons — `pgrep -lf plyd` shows only `~/.local/bin/plyd`);
`PLY_NO_RELAUNCH` unset; the `.plyd.version` sidecar present from the
previous install (the first install of this feature takes the cold
path by design — do the measurement on the *second* install); no
`ply attach` windows open (they reconnect too, but the measurement is
about the main window).

## Builder brief

You are implementing daemon hot-swap in plyterm
(`/Users/vgupta/source/rust/plyterm`). Read `CLAUDE.md` first; every
rule there applies, especially: never hold the `Mux` lock while
awaiting a `Session` lock, append protocol variants at the end and
bump `PROTOCOL_VERSION` in the same commit, a test for a fix must fail
without the fix, wait on conditions not sleeps, unique short temp tags
for daemon tests. Do NOT run `scripts/install.sh`, do NOT signal or
kill the user's running `ply`/`plyd`, do NOT connect to the live
socket; all daemon work happens in throwaway `plyd`s under test dirs.
Do not commit; leave the tree green and report.

Read the **Design** section above in full; it is the spec. Then:

1. **Protocol**: append `ClientMsg::UpgradeDaemon` (unit variant) at
   the end of `ClientMsg` in `crates/ply-protocol/src/lib.rs`; set
   `PROTOCOL_VERSION = 13`; extend the history comment. Every daemon
   integration test sends `PROTOCOL_VERSION`, so they follow.
2. **pty_adopt.rs**: `AdoptedMaster { fd: OwnedFd }` implementing
   `portable_pty::MasterPty`, `AdoptedChild { pid, status: Option }`
   implementing `portable_pty::Child` (and `ChildKiller` if the trait
   split requires it — check the 0.9 docs via `cargo doc` or the
   source in `~/.cargo/registry`). Use `libc` directly (already a dep):
   `ioctl(fd, TIOCSWINSZ, &winsize)`, `tcgetpgrp`, `dup`, `waitpid`
   with and without `WNOHANG`, `kill(pid, SIGHUP)`. `clear_cloexec(fd)`
   / `set_cloexec(fd)` via `fcntl(F_GETFD/F_SETFD)`. Unit test 8.
3. **handoff.rs**: the manifest types from the design, `const
   HANDOFF_MAGIC: &[u8] = b"PLYHOF\x01"`, `encode`, `decode` (magic +
   `take_from_bytes` + empty remainder), `path()` =
   `sock::socket_path()?.with_file_name("handoff")`, `write(path, &m)`
   with mode 0600, `read_and_remove(path)`. Unit test 7.
4. **mux.rs**:
   - `Pane::handoff_entry(&self) -> Option<HandoffPane>`: lock term,
     take `dump_state()`, `dump_scrollback(REPLAY_MAX_HISTORY_ROWS)`,
     `size()`, `seq`; `master.as_raw_fd()`, `child.process_id()`.
   - `Pane::adopt(id, rows, cols, events_tx, entry) -> Result<Pane>`:
     build `AdoptedMaster`/`AdoptedChild`, a `Term::new(rows, cols)`
     fed with `history` then `screen` (verify with test 9 which order
     reproduces screen + history; if `dump_state` already carries
     history, drop the separate field), then start the same reader
     thread `spawn_with` does (factor the reader-thread body out into
     a function both call — do not duplicate it). On adopt, call
     `try_wait` once: an already-exited child publishes `PaneExit`.
   - `Mux::hot_swap(&mut self, path: &Path) -> Result<()>`: preflight
     `--version`, `persist_all`, gather entries from every session
     (one session lock at a time, never two), clear `FD_CLOEXEC` on
     every master fd and the listener fd, write the manifest, `execv`
     via `std::os::unix::process::CommandExt::exec` on
     `Command::new(path).arg("--adopt").env("PLYD_HANDOFF", manifest)`.
     If `exec` returns (it only returns on error): restore CLOEXEC,
     remove the manifest, return the error.
   - `Mux::adopt_from_manifest(&mut self, m: Manifest)`: for each
     session, `storage.load_layout(name)`, rebuild windows exactly as
     `recreate_from_saved` does but with identity id mapping and
     `Pane::adopt` instead of `spawn_restored`; panes in the layout but
     missing from the manifest fall back to `spawn_restored`; set the
     pane-id counter to `max(next_pane_id, ids seen + 1)`.
   - At startup record `(exec_path, sha256)`; `fn upgrade_available()
     -> Option<PathBuf>` recomputes the hash of `PLYD_EXEC_PATH` or
     `current_exe()` and compares. sha256: add the `sha2` crate at the
     workspace level (check it's not already there) or shell out to
     `shasum` — prefer the crate.
5. **main.rs**: parse `--adopt`; when set, skip the already-running
   probe, read `PLYD_HANDOFF`, `UnixListener::from_std(unsafe {
   std::os::unix::net::UnixListener::from_raw_fd(listen_fd) })` (set
   nonblocking first), open storage, `adopt_from_manifest`, remove the
   manifest, log `adopted N panes in M sessions`. Add
   `SignalKind::user_defined1()` to the select; on it, `hot_swap` with
   the current exec path regardless of hash. Keep SIGTERM/SIGINT as
   they are.
6. **connection.rs**: handle `UpgradeDaemon` (reply `Error("plyd is
   already current")` when `upgrade_available()` is `None`, else
   `Ack` then `hot_swap`; on `hot_swap` error reply `Error(e)`). Change
   the same-protocol/different-version `Hello` arm: if
   `upgrade_available()` is `Some(p)`, send `VersionMismatch` then
   `hot_swap(p)`; else today's persist-and-exit. The different-protocol
   arm: same rule (swap if available, else today's `Error`).
7. **client.rs**: on `VersionMismatch`, instead of
   `wait_for_daemon_exit`, loop connecting + `Hello` until success or
   10 s (the pid may not change). On daemon EOF/error in the read task
   at any later point, reconnect with backoff (100 ms, ×2, cap 1 s,
   10 s total), re-send `Attach` for the current session with the
   current size, and surface a one-line status if it gives up. Make
   sure the existing `ensure_connection` spawn path is NOT reached
   while the listener fd is alive (a connect that blocks is not a
   failure).
8. **palette + app**: `upgrade` → `Action::Upgrade` (append) →
   `ClientMsg::UpgradeDaemon`; help chip next to the restart one;
   `restart now` unchanged.
9. **install.sh**: write `.plyd.version` from `"$SOURCE_DIR/plyd"
   --version`; in `relaunch_running_app`'s plyd-changed branch, read
   the *previous* `.plyd.version` (capture before the install loop
   overwrites it); if it is ≥ the version in `Cargo.toml` of this
   change (hard-code the release number the maintainer assigns at
   release time; until then use the current workspace version), send
   `pkill -USR1 -x plyd`, wait for `$XDG_RUNTIME_DIR/ply/handoff` (or
   the macOS default runtime dir — reuse how `sock.rs` derives it; the
   script already knows the socket path logic or can ask `ply` for
   it) to disappear, then do the window relaunch; else today's notice.
   Test the branch logic the way the previous installer change was
   tested: extract the function with `sed`, stub `pgrep`/`pkill`/
   `nohup`, run the cases in the scratchpad, and paste the output.
10. **Tests 1–6** in `crates/ply-daemon/tests/hotswap.rs`, copying the
    helper shape from `tests/resize_stream.rs`. Sabotage each guard
    once and show the failure.
11. **Docs**: `docs/ARCHITECTURE.md` "Daemon upgrade" subsection (the
    mechanism in ~15 lines, mention the microsecond read-loss gap),
    `docs/UPGRADING.md` §1 (installs no longer end shells once you are
    on this release; the first install of it is the last cold one),
    `CLAUDE.md` install bullet + a rule "never exec without the
    `--version` preflight and a written manifest; never clear CLOEXEC
    on anything but PTY masters and the listener", `CHANGELOG.md`
    `[Unreleased]` → `### Added`.

Gates: `cargo fmt --all --check && cargo clippy --workspace
--all-targets` silent; `cargo test --workspace --no-fail-fast` green
(`pane_exit` is known-flaky under parallel load — rerun it alone if it
is the only failure); `cargo build --release`; `bash -n
scripts/install.sh`. Report per-file changes, the sabotage evidence
for each new test, gate output with counts, anything in the design
you had to deviate from and why, and anything that can still end a
shell.
