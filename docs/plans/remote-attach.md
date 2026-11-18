# Remote attach: a ply window on another computer's plyd

## Goal

Open a ply window on this Mac that shows and drives the sessions of a
plyd running on another machine (the work Mac, the Arch box), the way
`ssh host -t tmux attach` does. The remote shells keep running when the
window closes or the network drops. Nothing about the local path (local
windows, local plyd, hot-swap, installs) changes.

## Design

1. **Transport is SSH, not a new network listener.** `ply attach
   --host H [session]` runs `ssh H ply __bridge`, and the window speaks
   the normal postcard protocol over the ssh child's stdin/stdout.
   *Why:* SSH already gives auth (keys, agent, Tailscale SSH),
   encryption and reachability. A TCP/TLS listener on plyd would add an
   attack surface to the process that holds every shell and the
   encrypted state, plus key management. plyd's socket stays
   user-only and local.

2. **`ply __bridge` is a byte pipe with a version gate in front.** It
   runs on the remote host as that host's own installed `ply`. It reads
   the client's first frame (`Hello`) and checks it against itself and
   the running remote daemon *before* plyd sees it:
   - client `version` and `protocol_version` must equal the bridge's;
   - the running plyd must be the same release (step 3);
   - any mismatch → the bridge writes `ServerMsg::Error("<host> runs ply
     X, this window is ply Y — install the same release on both")` and
     exits. plyd is never contacted.
   Once all three match, it connects to the local socket, forwards the
   `Hello` and copies bytes both ways until either side closes.
   *Why:* a `Hello` from another release makes plyd step aside (hot-swap
   or persist-and-exit, `connection.rs::hello_verdict`/`step_aside`).
   From a local window that is the upgrade path. From a remote window it
   would restart someone's daemon from another computer. The gate makes
   that impossible by construction, without touching `hello_verdict`.

3. **plyd publishes its running version in a file:**
   `<runtime dir>/ply/version` (beside `sock`). It is written at
   startup and again after every hot-swap exec, with `CARGO_PKG_VERSION`
   and `PROTOCOL_VERSION` on one line. The bridge reads it. A missing
   file (a daemon older than this change) means refuse. *Why:* the
   bridge must learn the daemon's release without sending a `Hello`,
   which is the one thing that triggers a swap. `.plyd.version` in
   `~/.local/bin` records what was *installed*, not what is *running*.
   They differ for a stale daemon, which is the dangerous case.

4. **No local plyd spawning for a remote window.** `ensure_connection`
   spawns plyd when the socket is missing. A remote window never does:
   if the remote daemon isn't running, the bridge reports "no plyd
   running on H" and the window shows it. *Why:* starting a daemon on
   another machine from here would start it without that machine's
   keychain session, so the state would be locked. That's a confusing
   half-state; better to say so.

5. **The client transport becomes a trait object, not `UnixStream`.**
   `client.rs` hard-codes `UnixStream` (connect, `into_split`,
   reconnect). Introduce a `Transport` that yields a boxed
   `AsyncRead + AsyncWrite` pair: `Unix(path)` (today's code, unchanged
   behaviour) or `Ssh { host, ssh_args }`. *Why:* one seam, and the
   local branch stays byte-for-byte the code that works today.

6. **Reconnect like a daemon swap, with a visible state.** When the ssh
   child exits, the existing reconnect loop (`Reattach`) re-runs the
   bridge with backoff (0.5 s → 5 s, forever) and the window shows a
   one-line "reconnecting to H…" banner over the last frame. The remote
   panes keep running. ssh is launched with
   `-o ServerAliveInterval=10 -o ServerAliveCountMax=3` and, if the
   user's ssh config has a ControlMaster, it is used as-is. *Why:* a
   laptop sleeping or changing networks is the normal case, not an
   error.

7. **Local-filesystem features are off in a remote window.** The file
   finder (⌘e, ⌘g f), ripgrep (⌘f, ⌘g g), drag-and-drop paths and
   Kitty graphics `t=f`/`t=t` (file-path transmission) read *this*
   Mac's disk using the remote pane's cwd. In a remote window they show
   "not available on a remote window (phase 2)" instead. OSC 52
   clipboard, hyperlinks, copy mode, copy output, search, themes and
   every pane/tab/session action work unchanged. `ply-ai` runs on the
   remote host as a pane command, so it uses that host's config.
   *Why:* silently searching the wrong disk is worse than a clear "not
   yet".

8. **The window says where it is.** The tab bar shows `H:` before the
   session name, and the OS window title carries the host. *Why:*
   typing into the wrong machine's shell is the main way this feature
   could hurt.

9. **Hosts in config, optional.** `[remote] hosts = { mini =
   "vgupta@mac-mini", work = "work-mac" }` in `config.toml`. `--host`
   takes a key from that table or a raw ssh destination. The palette
   gets `attach <host>[:<session>]`. *Why:* short names, and the ssh
   destination stays whatever the user's `~/.ssh/config` already knows.

10. **Out of scope (phase 2, its own plan):** remote sessions in the
    local ⌘o picker; finder and ripgrep running on the remote host
    through the bridge; mosh-style local echo. Phase 1 is "it works
    and is safe". Phase 2 is "it feels local".

**What does not change:** `hello_verdict`, `step_aside`, the hot-swap
manifest, the lock order, persistence, the keymaps, the local
`ensure_connection` path. The daemon's only change is writing one file.

## Files

- `crates/ply-daemon/src/main.rs`: write `<runtime>/ply/version` at
  start and after adopt (the hot-swap exec path); remove it on clean
  shutdown.
- `crates/ply-daemon/src/sock.rs`: the runtime-dir helper the version
  path is derived from (so the bridge and the daemon agree).
- `crates/ply-gui/src/client.rs`: `Transport` (Unix | Ssh), boxed
  read/write halves, a reconnect loop parameterised by transport, no
  spawn for Ssh.
- `crates/ply-gui/src/bridge.rs` (new): `ply __bridge`, the
  read-Hello / gate / connect / copy loop.
- `crates/ply-gui/src/main.rs`: `attach --host`, the `__bridge`
  subcommand.
- `crates/ply-gui/src/app.rs`: remote flag on the window; banner while
  reconnecting; host in the tab bar and title; gate the local-fs
  actions (files, ripgrep, drop, graphics file transmission).
- `crates/ply-config/src/lib.rs`: `[remote] hosts`.
- `crates/ply-palette/src/lib.rs`: `attach <host>[:<session>]`.
- `docs/USER_GUIDE.md`, `docs/ARCHITECTURE.md` (process model: the
  bridge), `CHANGELOG.md`, `README.md` (one line).

No `ply-protocol` change: the bridge reuses `Hello` and
`ServerMsg::Error`, so `PROTOCOL_VERSION` does not bump.

## Tests that must pass

1. `bridge_refuses_other_release` (ply-gui unit/integration). A bridge
   given a `Hello` with a different `version`, and one with a different
   `protocol_version`, replies `Error` naming both versions. A scratch
   plyd (per-test `XDG_RUNTIME_DIR`/`PLY_STATE_DIR`, short tag) is
   still running with the **same pid** and its session still has its
   pane afterwards. Sabotage: forward the Hello without checking. The
   scratch daemon steps aside and the test must go red.
2. `bridge_refuses_stale_daemon`: the version file says another release
   (or is missing). The bridge refuses and the daemon is untouched.
3. `bridge_round_trip`: through the bridge (driven over a pipe pair,
   no ssh), `Attach`, `SendInput` of `printf 'PLY%s\n' MARKER` and
   reading `PaneOutput` containing `PLYMARKER` all work, and
   `ListSessions` matches a direct-socket client's answer.
4. `version_file_follows_the_daemon`: after start the file holds this
   build's version. After a scratch hot-swap (the existing hot-swap
   test harness) it holds the new one. After SIGTERM it is gone.
5. `remote_window_never_spawns_plyd`: `Transport::Ssh` whose bridge
   reports "no plyd running" surfaces that error and does not exec
   `plyd` locally (assert on a fake ssh: a script that prints the
   error frame).
6. `reconnect_after_transport_drop`: a fake-ssh transport that dies
   after the first `Attached`. The client re-runs it and re-attaches to
   the same session, and the pane id is unchanged.
7. Config: `[remote] hosts` parses. An unknown `--host` key is used as
   a raw destination.
8. The full workspace loop stays green (`cargo fmt --check`,
   `cargo clippy --workspace --all-targets` silent,
   `cargo test --workspace --no-fail-fast`).
9. A manual check across two real machines, recorded in the PR body:
   attach, type, sleep the laptop for 60 s, wake, reconnect, see the
   same panes with output produced while asleep.

## Measurement

- **Local path unchanged (the constraint):** `PLY_LATENCY=1` p50/p95
  keystroke-to-frame on a local window, before and after, same window
  size, same font, same session, nothing else running in the pane, 3
  runs × 500 keystrokes. They must not regress beyond run-to-run
  noise. Also check that local `ply attach` connect time is
  unchanged.
- **Remote feel:** keystroke-to-echo on a remote window over (a) LAN /
  Tailscale direct and (b) a relayed path. Report it next to `ping` RTT
  to the same host. The target is RTT + ≤ 5 ms of ply overhead. Hold
  constant: wired vs Wi-Fi stated, no large transfers on the link, the
  remote host idle, the same pane program (`cat`).
- **Reconnect:** time from network restored to first fresh frame, 5
  trials, with ControlMaster off (worst case).
- **Bandwidth:** bytes over the bridge for `seq 1 200000` in one pane,
  versus the same through the local socket. They should be roughly
  equal; the bridge must not add framing.

## Builder brief

You are implementing phase 1 of remote attach for plyterm
(`/Users/vgupta/source/rust/plyterm`). Read `CLAUDE.md` first and
follow it exactly (the loop, the commit style, CHANGELOG, never probing
the user's plyd with a mismatched Hello, test isolation with short
`/tmp/p{pid}xx` dirs). Then read `docs/ARCHITECTURE.md` ("Process
model", "Daemon upgrade (hot-swap)"), `crates/ply-gui/src/client.rs`,
`crates/ply-daemon/src/connection.rs` (`hello_verdict`, `step_aside`)
and `crates/ply-gui/src/cli.rs` (how CLI subcommands talk to plyd).

Goal: `ply attach --host <H> [session]` opens a window driving the
plyd on host H through `ssh H ply __bridge`. The design above is
decided. Implement it in this order, one focused commit each, the
workspace loop green after each:

1. **daemon: publish the running version.** Write
   `<runtime>/ply/version` (same dir as the socket; reuse `sock.rs`'s
   path logic) containing `"<CARGO_PKG_VERSION> <PROTOCOL_VERSION>\n"`.
   Write it at startup, after a hot-swap adopt, and remove it on clean
   SIGTERM shutdown. Atomic write (tmp + rename), mode 0600. Test 4.
2. **cli: `ply __bridge`.** In a new `bridge.rs`: read one frame from
   stdin and require it to be `ClientMsg::Hello`. Compare against
   `env!("CARGO_PKG_VERSION")` and `PROTOCOL_VERSION`, then read the
   version file. On any mismatch or a missing file, write one
   `ServerMsg::Error` frame naming host (`hostname`), both versions and
   the fix, then exit 1, **without connecting to the socket**. Otherwise
   connect, write the Hello frame, then `tokio::io::copy_bidirectional`
   between stdio and the socket. Tests 1–3. For test 1, sabotage the
   gate once and watch the scratch daemon step aside (red) before
   trusting green.
3. **gui: `Transport`.** Refactor `client.rs` so connect / hello /
   reconnect work on a boxed `AsyncRead + AsyncWrite + Unpin + Send`
   pair. `Transport::Unix` must remain exactly today's behaviour,
   including `ensure_connection`'s spawn and the version-mismatch
   retry. `Transport::Ssh { dest }` spawns `ssh -T -o
   ServerAliveInterval=10 -o ServerAliveCountMax=3 <dest> ply
   __bridge` (stdin/stdout piped, stderr captured for the error
   banner). It never spawns plyd, and it treats a `ServerMsg::Error`
   reply to `Hello` as final (no retry loop of Hellos). Tests 5, 6 with
   a fake `ssh` (a script on a temp PATH that execs the locally built
   `ply __bridge` against a scratch plyd).
4. **gui: `attach --host`, config, palette.** Parse `--host`, resolve
   it through `[remote] hosts`, and add palette `attach host[:session]`.
   Test 7.
5. **gui: remote window UX.** Host prefix in the tab bar and window
   title. A "reconnecting to H…" banner while the transport is down.
   Gate files / ripgrep / drag-drop paths / Kitty graphics file
   transmission with a toast "not available on a remote window". Prefer
   renderer unit tests. For a live look use `PLY_NO_FOCUS=1
   PLY_CONFIG=<scratch> ply attach plytest` per CLAUDE.md, never the
   user's windows.
6. **docs + release.** USER_GUIDE section "Remote windows" (setup:
   the same ply release on both machines, ssh key access, plyd running
   on the remote). ARCHITECTURE process-model note. CHANGELOG
   `[Unreleased]` entries in the existing voice. Then release as a
   minor bump per `docs/RELEASING.md`. Install with
   `PLY_SKIP_MACAPP=1 ./scripts/install.sh --upgrade`.

Do not change `hello_verdict`, `step_aside`, the protocol enums, the
keymaps or persistence. If you find you need to, stop and report why.
Report the Measurement numbers (local latency before/after at minimum;
remote numbers if a second machine is reachable, else say so).
