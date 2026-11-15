# Developer documentation

Ermine is a keyboard-driven browser in Rust: a re-implementation of qutebrowser on
Chromium through CEF 156, with winit for windows, egui on wgpu for the chrome (tab bar,
statusbar, command line), and a JSON-RPC socket for scripts. These pages are for people
changing Ermine; the user-facing reference is [`docs/RPC.md`](../RPC.md),
[`docs/INTERFACES.md`](../INTERFACES.md) and [`docs/SSO.md`](../SSO.md).

| Page | What it covers |
|---|---|
| [ARCHITECTURE.md](ARCHITECTURE.md) | crates, processes and threads, key routing, windows/tabs/panes, the JS bridge, hints, `ermine://`, config, RPC, subsystems, platform glue |
| [BUILDING.md](BUILDING.md) | dev and release builds, the bundle, CEF and `CEF_PATH`, macOS and Linux specifics, environment variables |
| [TESTING.md](TESTING.md) | unit tests, `tests/smoke.sh`, driving the real app, test pages and servers, the rules, writing a smoke check |
| [CONTRIBUTING.md](CONTRIBUTING.md) | commits, versions and the CHANGELOG, the 1.0 interface freeze, porting from qutebrowser, code style |
| [COOKBOOK.md](COOKBOOK.md) | recipes: a command, a setting, a binding, an RPC method or event, an `ermine://` page, a hint target, a page script, a smoke check |
| [../RELEASING.md](../RELEASING.md) | cutting a release |
| [../PERFORMANCE.md](../PERFORMANCE.md) | `tools/perf.py`: startup, memory, CPU and key latency, the targets and the numbers per release |

[`CLAUDE.md`](../../CLAUDE.md) at the repository root is the dense internal map that
these pages are written from: every module in a line or two and the hard-won rules. Read
it once you know your way around.

## Five minutes

**The crates.** `crates/ermine-core` is the brain: keys, the binding trie, modes,
commands, settings and config, hints, the pane model. It is pure (no files, sockets,
windows or web views) and carries the qutebrowser tests it ports. `crates/ermine-app` is
the browser: CEF, winit, egui and the `Shell` that ties them to the core.
`crates/ermine-rpc` is the RPC protocol and the Rust SDK, `crates/ermine-cli` a client
for the shell, `crates/xtask` the build and test tooling (`cargo xtask bundle`,
`cargo xtask keys`). `sdks/python` and `sdks/node` are dependency-free SDKs;
`examples/` holds remote-command scripts in all three languages.

**The one idea to hold on to.** The shell lives in a main-thread `thread_local`, so CEF's
callbacks can reach it. A key arrives in `on_pre_key_event`, goes through the
`ModeManager` synchronously, runs its command, and only then does CEF learn whether the
page gets the key. Mode changes therefore never wait for the event queue, and the next
key always sees the right mode. The price is two rules: CEF's pump runs with no `Shell`
borrow held, and other threads reach the shell only through `call_on_main`.

**Where to start reading.**

1. `crates/ermine-core/src/lib.rs`, then `modeman.rs` and `keyparser.rs`: how a key
   becomes a command line.
2. `crates/ermine-core/src/commands.rs` and `runner.rs`: how a command line becomes an
   `Invocation`.
3. `crates/ermine-app/src/main.rs`: startup, from the CLI flags to `run_app`.
4. `crates/ermine-app/src/shell.rs`: the top (the thread-local, `pump`, `shell::App`),
   then `ErmineKeyboardHandler`, `page_key_press`, `process_mode_events` and the
   `execute` match. The `shell/*.rs` files are the same `Shell`, split by topic.
5. `crates/ermine-app/src/shell/panes.rs` and `windows.rs`: windows, tabs and panes.

**Build, run, test.**

```sh
export ERMINE_DIR=$(mktemp -d) ERMINE_FOREGROUND=1 RUST_LOG=ermine=debug   # a throwaway profile
export ERMINE_TEST_BACKGROUND=1 ERMINE_TEST_KEY=$(openssl rand -hex 32)      # macOS: no Keychain items (TESTING.md)

cargo test -p ermine-core                                         # the core's suites; no CEF needed
cargo xtask bundle                                                # the first run downloads CEF
./bundle/Ermine.app/Contents/MacOS/ermine https://example.com &   # Linux: ./bundle/ermine
./bundle/Ermine.app/Contents/MacOS/ermine-cli tabs                # drive it over RPC; :quit ends it
python3 -I tools/check-interfaces.py                              # docs vs code, before you commit
```

`ermine-cli` finds the browser through `ERMINE_DIR` (one RPC socket per home directory),
so run it with the same environment; Linux has `./bundle/ermine-cli`.

macOS needs CMake and Ninja for the first build (`brew install cmake ninja`); Linux needs
X11 (or XWayland). See [BUILDING.md](BUILDING.md) for the rest, and
[TESTING.md](TESTING.md) for the gates to run before sending a change. There is no CI
gate: the gates are local, plus `tests/smoke.sh` on a Linux box.
