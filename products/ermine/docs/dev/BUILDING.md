# Building and running

Ermine builds with Cargo on macOS (Apple Silicon) and Linux (x86_64, X11). There is no CI
gate: contributors build on their own machines, and the maintainer builds the release
tarballs locally (`docs/RELEASING.md`).

## Requirements

- Rust 1.85 or newer (the workspace uses edition 2024).
- macOS: Xcode's command-line tools, CMake and Ninja (`brew install cmake ninja`). The
  `cef` crate builds CEF's C++ wrapper (`libcef_dll_wrapper`) with them.
- Linux: a C toolchain, `pkg-config` and the GLib headers (`glib-sys`). Linux builds no
  C++ wrapper today, but the README lists CMake and Ninja for both platforms (`pacman -S
  cmake ninja`), and having them costs nothing if a `cef` update starts using them. To run
  the browser you need CEF's runtime libraries: on Ubuntu 24.04 the package list in
  `.github/workflows/ci.yml` (`libnss3`, `libgtk-3-0t64`, `libxkbcommon-x11-0`, ...) is a
  known-good set.
- About 2 GB of disk for CEF, per build profile (see [CEF](#cef-download-and-cef_path)).

## The two builds

```sh
cargo build -p ermine-app          # compile check: fast, but the result does not run
cargo xtask bundle                 # debug bundle you can run
cargo xtask bundle --release       # release bundle (thin LTO, stripped; what install.sh uses)
```

`cargo build -p ermine-app` is enough to check that the code compiles, and
`cargo build -p ermine-core` / `cargo test -p ermine-core` need nothing but Rust. Running
the browser needs the bundle.

`cargo xtask` is an alias (`.cargo/config.toml`) for `cargo run -p xtask --`. `bundle`
(`crates/xtask/src/main.rs`) builds `ermine` and `ermine-cli` (and `ermine-helper` on
macOS) for the chosen profile and assembles:

| Platform | Output | Layout |
|---|---|---|
| macOS | `bundle/Ermine.app` | `Contents/MacOS/ermine` and `ermine-cli`; `Contents/Frameworks/` holds `Chromium Embedded Framework.framework` and five helper apps (`ermine Helper.app`, `ermine Helper (GPU).app`, `(Renderer)`, `(Plugin)`, `(Alerts)`), each running `ermine-helper`; `assets/mac/ermine.icns` becomes the bundle icon |
| Linux | `bundle/` | `ermine`, `ermine-cli`, `libcef.so`, Chromium's resources (`icudtl.dat`, `*.pak`, `locales/`), `chrome-sandbox`, `ermine.png` |

On macOS the bundle is assembled as `ermine.app` (the `cef` crate names it after the
executable) and renamed to `Ermine.app` in two steps, because on a case-insensitive
filesystem the two names are the same entry. On Linux a release bundle strips `libcef.so`
(1.4 GB with debug symbols, about 250 MB without).

## Run from the bundle

```sh
./bundle/Ermine.app/Contents/MacOS/ermine https://example.com     # macOS
./bundle/ermine https://example.com                               # Linux
```

The binaries must run from the bundle because CEF finds its framework, resources and
helpers relative to the executable:

- macOS: `main()` loads `Chromium Embedded Framework.framework` from the enclosing app
  bundle (`library_loader::LibraryLoader`) and fails with "failed to load CEF framework;
  run via `cargo xtask bundle`" when it is not there; Chromium starts the helper apps from
  `Contents/Frameworks/`.
- Linux: the binary carries an `$ORIGIN` rpath (`crates/ermine-app/build.rs`), so
  `libcef.so` is found next to it without `LD_LIBRARY_PATH`, and `main()` points CEF at the
  resources in the executable's directory (falling back to the CEF directory the build
  downloaded when `icudtl.dat` is not there).

Launch the executable by path. `open -a Ermine` goes through Launch Services, which may
pick `bundle/Ermine.app` from a source tree instead of `/Applications/Ermine.app` (same
bundle id), or the other way round.

### Installing your build

`./scripts/install.sh` is the one entry point for installing: it uses `$ERMINE_BUNDLE`,
else an existing `bundle/`, else runs `cargo xtask bundle --release`, then installs to
`/Applications/Ermine.app` plus a `~/.local/bin/ermine` launcher (macOS) or
`~/.local/lib/ermine` plus a symlink and a desktop entry (Linux). `--upgrade` installs the
bundle and leaves `~/.ermine/` alone. The script's header lists its overrides.

## CEF download and `CEF_PATH`

The first build downloads CEF (a 330 MB archive, about 1.5 GB extracted on Linux) through
the `cef-dll-sys` build script:

- Without `CEF_PATH`, it extracts CEF into its own `OUT_DIR`:
  `target/<profile>/build/cef-dll-sys-*/out/cef_<os>_<arch>`. That is per profile and per
  build hash, so a debug and a release build each download it, and so does a fresh
  worktree.
- With `CEF_PATH` set, it uses `$CEF_PATH/<cef version>/cef_<os>_<arch>` (for CEF 156:
  `$CEF_PATH/156.0.26/cef_macos_aarch64`), downloading there if it is missing. Set it once
  in your shell profile to share one copy between profiles and checkouts:

  ```sh
  export CEF_PATH=~/.cache/ermine-cef
  ```

`cargo xtask bundle` needs `CEF_PATH` in its environment too, not only the build:
`cef::build_util::linux::bundle` reads it again at run time to find the files it copies.

## macOS

- **C++ wrapper**: the build compiles CEF's `libcef_dll_wrapper` with CMake and the Ninja
  generator. "ninja not found" from the `cef-dll-sys` build script means Ninja is missing.
- **Helpers**: `crates/ermine-app/src/bin/ermine_helper.rs` is the entry point of every
  sub-process (renderer, GPU, utility). It must register the same custom schemes as the
  browser process (`src/custom_schemes.rs`); see
  [ARCHITECTURE.md](ARCHITECTURE.md#processes).
- **Sandbox**: the `sandbox` feature (on by default) enables CEF's macOS sandbox in the
  helpers.
- **Keychain**: the store key (`db-key`) and Chromium's cookie key (`cookies`) are login
  Keychain items of service `dev.dhishumb.ermine` (a scratch `ERMINE_DIR` gets accounts of
  its own). Every new build is a new program to the Keychain, so a development build run
  on a real profile opens with its store closed until `ermine store unlock` (run from the
  bundle in a terminal) has been allowed. Test instances use `ERMINE_TEST_BACKGROUND=1`
  (Chromium's mock cookie key) and `ERMINE_TEST_KEY` or `ERMINE_TEST_KEYCHAIN` for the
  store (TESTING.md), so they add no Keychain items.
- **Codesigning**: a bundle from `cargo xtask bundle` is unsigned, which is fine for
  development. `scripts/install.sh` signs the installed copy with a stable self-signed
  identity, `ermine-codesign`, created in the login keychain on the first install (one
  password prompt), so that macOS privacy grants (Downloads, camera, microphone) survive
  upgrades. `ERMINE_CODESIGN_CERT=name` signs with another identity,
  `ERMINE_SKIP_CODESIGN=1` skips signing.
- **Entra ID sign-in** depends on the bundle id `com.dhishumb.ermine`, which the Enterprise
  SSO extension checks against its allowlist (`docs/SSO.md`).
- New windows may open on a secondary display; `screencapture -x a.png b.png c.png`
  captures every display.

## Linux

- **X11 only.** CEF can only be parented into a native window on X11, so Ermine passes
  `--ozone-platform=x11` and builds its winit loop for X11. On Wayland it runs through
  XWayland.
- **No C++ wrapper**: on Linux `cef-dll-sys` links `libcef.so` directly and copies the CEF
  runtime files next to the build output; only macOS (and Windows) run CMake.
- **The chrome's renderer.** The tab bar, statusbar and command line are egui on wgpu.
  On machines without a GPU (Xvfb, VMs) wgpu has two software paths, and both present:
  - Mesa's Vulkan, **lavapipe** (Arch `vulkan-swrast`, Ubuntu `mesa-vulkan-drivers`),
    preferred when installed;
  - Mesa's GL (**llvmpipe**) on EGL's X11 platform. `VK_DRIVER_FILES=/nonexistent` hides
    the Vulkan drivers and forces this path.

  The GL path needs the display handle that `ui::Gfx::new` passes to
  `InstanceDescriptor::new_with_display_handle`. Without one, wgpu takes EGL's surfaceless
  platform, which cannot present: the symptom is `adapter: NotFound` (seen in an
  ubuntu:24.04 container without lavapipe). `WGPU_BACKEND` is not read; Ermine has no
  `_from_env` constructor.
- **Sandbox**: on Ubuntu 24.04 AppArmor forbids unprivileged user namespaces and a
  bundle's `chrome-sandbox` is not setuid, so Chromium finds no usable sandbox.
  `sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0` allows it (the CI
  workflow does this).
- **Headless**: `Xvfb :99 -screen 0 1600x1000x24 &` and `DISPLAY=:99` are enough for
  anything driven over RPC. Tests that send keys or mouse events with `xdotool` also need
  a window manager (`openbox`). `import -window root shot.png` (ImageMagick) takes a
  screenshot. See [TESTING.md](TESTING.md).

## Environment

| Variable | Effect |
|---|---|
| `RUST_LOG` | log filter (`tracing_subscriber::EnvFilter`): `ermine=info` for startup and warnings, `ermine=debug` for the key parser, modes, commands and RPC requests, `ermine=trace` for raw key events and every pump. Targets match by prefix, so `ermine` covers `ermine_core` (where the key parser logs) as well as the browser's own `ermine::*` modules; `ermine_core::keyparser=debug` narrows it |
| `ERMINE_DIR` | the home directory instead of `~/.ermine`: config, Chromium profile (`cache/cef/`), sessions, logs. A fresh directory is a throwaway profile, and it gets its own RPC socket |
| `ERMINE_FOREGROUND=1` / `-f` | stay attached to the terminal and log to stderr. Without it, a start from a terminal re-launches itself detached and logs to `$ERMINE_DIR/ermine.log` |
| `ERMINE_NEW_INSTANCE=1` | start a new browser even if one already runs on this home directory, instead of handing the arguments to it over RPC. With the same `ERMINE_DIR` the second one then waits for, and fails on, Chromium's profile lock |
| `ERMINE_RPC_SOCKET` | the socket path, for the server and every client |
| `CEF_PATH` | where the build finds or downloads CEF (above) |
| `VK_DRIVER_FILES=/nonexistent` | Linux: force wgpu's GL path |

A typical development run:

```sh
cargo xtask bundle
ERMINE_DIR=$(mktemp -d) ERMINE_FOREGROUND=1 RUST_LOG=ermine=debug \
    ./bundle/Ermine.app/Contents/MacOS/ermine https://example.com
```

The log names every key decision (`definitive match for ...`), mode change
(`entered insert`, `left insert -> normal`) and command line (`command line: ...`).
Chromium's own log is `$ERMINE_DIR/cache/cef/cef.log` (warnings and up). Both keep the
last hour (errors a day) and no URL query (`docs/SECURITY.md`, "Logs"); the in-memory
tail of Ermine's log is `ermine://log`.

The test knobs `ERMINE_TEST_AUTH`, `ERMINE_TEST_CLIENT_CERT`,
`ERMINE_TEST_IGNORE_CERT_ERRORS` and `ERMINE_AUTH_SERVER_ALLOWLIST` are described in
[TESTING.md](TESTING.md#auth-and-certificates-toolstestserver).
