# Handover: moving earwig into klugutils

For whoever imports this repo as `products/earwig`. Written 2026-12-19 at
the commit that adds this file. Delete it once the move is done.

## State

- Branch `master`, clean tree, no remotes. Version 0.1.0, never released.
- Own Cargo workspace: `crates/earwig-core` (SDK, no UI), `crates/earwig-ui`
  (egui 0.36 widgets), `crates/earwig` (window + CLI, binary `earwig`).
  egui/eframe 0.36 with the same features as Pluck.
- macOS only in practice. Other systems compile against a stub.
- `rust-version = "1.100"` in the root `Cargo.toml` is the toolchain this
  was built with; no other product sets one that high. Check it.

## Gates

Run unsandboxed (several tests read other processes):

    cargo fmt --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo check -p earwig-core --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc -p earwig-core -p earwig-ui --no-deps
    cargo test --workspace --no-fail-fast

Last run here: 358 passed, 0 failed, 19 test binaries. The two screenshot
tours take about three minutes and write PNGs to `target/ui-tour` and
`target/ux-tour`. See `docs/TESTING.md`.

## What the installer needs to know

- Building the `earwig` crate needs `clang`: `build.rs` in `earwig-core`
  compiles the interposer dylib (arm64 + x86_64) when the `interpose`
  feature is on, which the `earwig` crate turns on. The dylib and the Python
  agent are embedded in the binary and written to the state directory at
  run time, so the binary installs as a single file.
- Shell integration, no sudo, safe to call from a script:
  `earwig install --shell-only` (also `--dry-run`, `--status`, exit 1 when
  not installed) and `earwig uninstall --shell-only`. It writes one marked
  block to `${ZDOTDIR:-$HOME}/.zshrc` (and `~/.bashrc` if that exists). The
  block embeds the absolute path of the binary that ran the install, so run
  it from the installed location (`~/.local/bin/earwig`), not the build dir.
- Packet capture is the only privileged step: plain `earwig install` creates
  the `access_bpf` group and a LaunchDaemon (`local.earwig.ChmodBPF`) and
  needs an administrator. klugutils installers use no sudo, so leave this
  as an optional step the user runs. It has never been run for real.
- No LaunchAgent, no daemon, no Keychain items, no macOS privacy grants.
- Files earwig keeps: `~/Library/Application Support/earwig/` (window.json,
  helpers/, shared proxy state, local CA in a 0700 directory). It does not
  use `klug-paths` yet; `EARWIG_STATE_DIR` and `EARWIG_CA_DIR` override the
  locations. Moving to `~/.klugutils/data/earwig` is not done.
- Version command for `klug.toml`: `earwig --version` prints `earwig 0.1.0`.

## Missing compared with the other products

`LICENSE` (Cargo says MIT), `CLAUDE.md`, `rustfmt.toml`, a `[profile.release]`
section, `scripts/install.sh`, `docs/RELEASING.md`, CI, code signing.

## Not verified on a real machine

- Anyone clicking through the real window beyond the owner's short tries;
  the UI is checked by headless screenshot tours.
- `earwig install` as an administrator, live packet capture, the in-window
  "Enable full capture" prompt.
- "Restart under earwig" clicked in the window (the CLI restart is tested).
- The zsh block in the owner's real `.zshrc` (tested with a real `zsh -i`
  under a temporary home).
- DynamoDB, S3, SQS and Lambda tracking on real traffic (fixtures only;
  Bedrock and STS were checked live).
- uvicorn `--reload`/`--workers`, Python 3.8, tokio servers and the x86_64
  interposer under in-process capture.

## Known gaps

- HTTPS contents are not visible in-process when TLS is linked statically
  (uv's Python, Node); use the proxy.
- Redaction does not cover log lines or command-line arguments.
- `Flow` and `FlowColumn` are not `#[non_exhaustive]`; adding to them breaks
  embedders that build or match them exhaustively.
- At 900 px the Traffic table hides Duration before the Summary column.
