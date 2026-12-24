# earwig — working notes for coding agents

earwig watches what a local program does on the network, in its logs and
on the CPU: an SDK (`earwig-core`), egui widgets (`earwig-ui`) and the
window plus CLI (`earwig`). Read `docs/ARCHITECTURE.md` for the shape and
`docs/DEVELOPER.md` for the gates; this file is the rules that are easy to
get wrong. It is the eighth klugutils product (since 0.2.0): macOS and
(since the Linux port) Linux, and installed only on machines where it was
named (`./klug setup earwig`).

## The loop

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings   # silent
cargo test --workspace --no-fail-fast                   # ~3 min, mostly the two headless tours
scripts/install.sh --upgrade                            # builds, signs, swaps ~/.local/bin/earwig
```

Plus the four `cargo check -p earwig-core` feature lines and the doc build
in `docs/DEVELOPER.md#the-gates`. The build needs the system `clang` for
the interposer (`xcode-select --install`); without it the build works and
says the interposer is unavailable.

Run the suite with a scratch `HOME` and `KLUG_HOME` (keep `CARGO_HOME`
and `RUSTUP_HOME` pointing at the real ones). Integration tests link
`earwig-core` without `cfg(test)`; anything that resolves earwig's folder
there would otherwise use (and move into) your real one.

## House rules (klugutils)

- **Every reported bug gets a scenario that fails before the fix.** Write
  the test (or `shared/klug-scenario` scenario) first, see it fail for the
  reported reason, then fix. A fix without one is not done.
- **Never hose the machine.** earwig degrades quietly when its
  environment is broken: no home, an unwritable folder, no clang, no
  display, no BPF access, a broken CA. The shell integration block and the
  proxy toggle must never break a shell or the network, with earwig
  present, broken, replaced or uninstalled. The block starts no
  process: it checks the binary (`[ -x ]` / `command -v`), then sources
  `shell-init.<sh>` from earwig's state folder only when that is a
  readable regular file whose first line starts
  `# earwig shell integration` (`proxy/rc.rs::block`); keep it so. A hung
  or replaced earwig must never hold up a new shell.
  The shared proxy only ever affects shells that opted in, and only while
  its state file names a live, listening loopback proxy.
- **Nothing held over a day.** Every long-lived in-memory structure in a
  long-running earwig (the window, the shared proxy) has a size bound and
  lets go of what has not been used for 24 hours, with a test for both.
  Present: one helper, `aging::AgedMap` / `AgedSet` / `RecentIds` (bound
  plus a 24 h sweep, at most every 10 min, injectable clock). Its users:
  the reverse-DNS cache (`dns.rs`); the tracker's process names and DNS
  answers (`session/conns.rs`); capture DNS names (`capture/mod.rs`); the
  hub's tap and in-process client addresses; the proxy's refused hosts;
  the hub's two-readings-of-one-call table (`session/samecall.rs`:
  20,000 connections and 50,000 row aliases, plus the writing thread
  per connection and server rows waiting for their caller's thread,
  20,000 each); exact step records (`profile/`: bounded per session,
  oldest first, nothing kept while profiling is off);
  the Traffic details panes (`earwig-ui/src/detail/`: built for the open
  row only, each body cut at 64 KB and a JSON tree at 5,000 values, let
  go when the row closes; the This call pane too);
  removed flow ids (`Hub::forgotten`: 50,000, let go a day after the
  last removal); step functions the agent found by itself
  (`_auto_steps`, `timed["pending"]`: `MAX_STEP_CODES` each, in the
  app's process, dropped with the exact-timing state); the window's
  own-packages list (`SessionView::found_own`: one project root, 200
  names; `own_deps` reads only pyproject.toml, uv.lock and package.json,
  never `.env`); the per-folder command memory (`app/projects.rs`,
  `projects.json`: 20 folders x 5 commands, forgotten after 90 days
  unused, the in-memory list let go after a day untouched); the login
  shell's environment (`login_env.rs`: read once, at most 3 s and 4 MB,
  memory only, let go after a day no start used it);
  profiles' per-sample times (`profile/timeline.rs`: 16 MB per list in
  the hub and the window, oldest windows first, and a window's times
  nobody read for a day; `Hub::sweep`, `SessionView::expire_unused`);
  tailed log files (`session/logs.rs`); CA leaf certificates
  (`proxy/ca.rs`, also remade after 7 days); other builds' helper folders
  (`inproc::prune_helpers`). Session tables have row caps plus a 64 MB
  budget for traffic and logs (bodies go first, and the row says so), and
  proxy-only sessions (pid 0) drop rows untouched for a day (`Hub::sweep`,
  `SessionView::expire_unused`). Heap snapshots keep their breakdown for
  the newest 20. Profiles are the user's data: bound only. The window
  reads its sessions in `App::logic`, so a hidden window does not pile up
  events. A bound that drops data says so once. The soak that measures
  all this is `soak_tests.rs` and `earwig-ui/tests/memory.rs` (ignored
  tests; `docs/ARCHITECTURE.md` "Memory"). A new cache or map gets both
  in the same change.
- **Commented config.** The window's settings are `config.toml` in the
  state folder (`earwig-core/src/config.rs`). Every option is in
  `OPTIONS`, and so in the template as a commented line with its default.
  A new option gets its `OPTIONS` entry, its Settings control and its
  `apply`/`value_text` arms in the same change. `set_value` changes one
  value's characters and nothing else: a user's file is never rewritten.
  `window.json` is state, not settings.
- **No menu bar.** Settings and Help are the gear and `?` buttons plus
  keys. Keys, the help, the hint row and `earwig keys` come from one
  table (`earwig-ui/src/keys.rs`); a new key is placed in its topic and
  the pinned hint rows are updated in the same change.
- **Administrator steps are the user's.** Only `earwig install` /
  `earwig uninstall` and klug (`./klug admin earwig`, and the step after
  an install in `klug setup` / `update` / `install`, which run exactly
  their `--dry-run` script) use `sudo`, and klug only at a terminal the
  user is sitting at, after saying what changes (the owner's choice of
  2026-12-19: packet capture is set up by default). `scripts/install.sh`,
  tests, rehearsals and agents never do: no `sudo`, no `earwig install`
  against the real home, no change to `/Library`, the trust store or the
  Keychain.
- **Signing.** `scripts/install.sh` signs with `SIGN_IDENTITY` (klug
  passes `klugutils-codesign`), else that identity if present, else ad hoc,
  and signs the interposer library the same way at build time
  (`EARWIG_SIGN_IDENTITY`). earwig keeps no Keychain item, so it never
  creates a certificate. Tests and agents sign ad hoc (`KLUG_SCRATCH=1`).
- **Data folder.** `~/.klugutils/data/earwig` (`datadir.rs`). 0.1.0's
  `~/Library/Application Support/earwig` is moved there once, entry by
  entry, never over anything; the CA must survive the move untouched (a
  trusted CA that changes breaks every shell that trusts it).

## Things that bite

- `earwig install` is privileged; `--dry-run` prints the script on stdout
  only and changes nothing. `install --status --json` is what klug reads
  (`schema`, `install.state`, `install.facts`); add fields, never rename.
- The boot script carries `BOOT_SCRIPT_VERSION`; bump it whenever the
  script's text changes, or `boot_script_current` reports an old one as
  current.
- **Linux.** `platform/linux.rs` and `proc_linux.rs` read `/proc`
  (`platform/procfs.rs` holds the pure parsers, tested on every OS).
  Capture without root goes through the helper (`capture_helper.rs`,
  `install.rs`): a root-owned copy of earwig with `cap_net_raw` only, at
  `/usr/local/lib/earwig/earwig-capture`, selected in `main` by its path.
  A capability on `~/.local/bin/earwig` would not survive the installer's
  swap; that is why it is a copy. Bump `HELPER_VERSION` whenever the
  helper's stream changes (its header line carries it), or an update
  talks to an old helper; it is what makes klug ask the password again.
  What Linux lacks reads "not available on Linux" (`caps.rs`), with no fix
  line. `cfg!(target_os = "macos")` decides words in shared code; keep
  both branches tested (`build_on(linux, ..)`, `linux_trust_instructions`).
  Check Linux with a container already installed and running (podman,
  `--memory 6g --cpus 4`, headless): clippy and the suite; the tours
  render with Mesa's software Vulkan. Never against megabox from here.
- Never start the window, a proxy on a real interface, or packet capture
  on a machine you do not own the desktop of. The tours (`ui_tour`,
  `ux_tour`) are headless (egui_kittest + wgpu to PNG); keep new UI tests
  that way.
- Don't fix clippy with `#[allow]`; restructure.
