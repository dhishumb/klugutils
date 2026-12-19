# Mixed Python + native debugging: the container proof

A hand-run proof that **one Python process that imports a pyo3 (Rust)
extension can be debugged by debugpy and lldb-dap at the same time**:
debugpy for the Python frames, lldb-dap attached to the same interpreter
pid for the Rust frames, both over the Debug Adapter Protocol, with a
client that talks to both at once - the shape the Editor's debugger
needs to offer "Python + native" on one app.

It runs **only inside a throwaway Linux container** (podman,
`rust:1-bookworm`). Nothing is attached to, started on, or read from the
host's processes: on the host the script only runs `podman run --rm`, and
its inside half refuses to start outside a container (it checks for
`/run/.containerenv` / `/.dockerenv`).

## Run it

```sh
products/kludge/tests/native-debug/run-in-container.sh            # lldb-dap from apt.llvm.org (LLVM 23)
products/kludge/tests/native-debug/run-in-container.sh --llvm 21  # another apt.llvm.org toolchain
products/kludge/tests/native-debug/run-in-container.sh --lldb debian  # bookworm's lldb 14 (lldb-vscode-14)
```

Needs podman and network inside the container (apt, apt.llvm.org,
crates.io, PyPI); about 2-3 minutes, most of it apt and the pyo3 build.
Exit 0 when every run passes. The container gets `--cap-add=SYS_PTRACE`
(lldb attaches to a process it did not start); podman's default seccomp
profile is kept. On a podman machine whose kernel has
`kernel.yama.ptrace_scope = 0` the proof also passed without the
capability (root in the container attaching to its own uid's process);
the capability is kept so a Yama scope of 1 does not stop it. `--rm`
removes the container at the end.

## What is in the folder

| Path | What |
|---|---|
| `nativedemo/` | A pyo3 0.25 crate built by maturin: `add_scaled(xs: list[int], k: int) -> int` with the locals `k`, `factor = k * 2`, `total`; the line marked `// BREAK-RUST` (after the loop) is the native breakpoint. |
| `app/main.py` | Imports `nativedemo` and calls `add_scaled([1, 2, 3], 5)` once a second, printing `tick N: ... = 60`; the line marked `# BREAK-PY` in `step()` is the Python breakpoint. `NATIVEDEMO_IMPORT_AFTER=<s>` delays the import. |
| `dap_proof.py` | A stdlib-only DAP client (socket / subprocess / json, `Content-Length` framing) that drives debugpy and lldb-dap together and prints a PASS / FAIL / INFO transcript. |
| `run-in-container.sh` | The entry: podman on the host, the build and both runs inside. |

Inside the container: `/src` (this folder, read-only) is copied to
`/work`; `python3 -m venv /work/app/.venv`, `pip install debugpy
maturin`, then `maturin develop` (a **debug** build, an editable install
into that venv) from `nativedemo/`. The adapter is chosen as the product
resolves it: `lldb-dap` on `PATH`, else `lldb-dap-N`, else
`lldb-vscode`, else `lldb-vscode-N`.

The app is started with
`.venv/bin/python -m debugpy --listen 127.0.0.1:<port> main.py`, twice:

- **late**: `NATIVEDEMO_IMPORT_AFTER=15` - the extension's `.so` loads
  after lldb attached, so the `.rs` breakpoint starts pending;
- **early**: the `.so` is already loaded when lldb attaches.

## What each step shows

| Step | Shows |
|---|---|
| A | debugpy: `initialize`, `attach {justMyCode: false}`, `configurationDone`; the debuggee's pid from the `process` event (`systemProcessId`) - the interpreter running `main.py`, not debugpy's adapter process. |
| B | lldb-dap started as a child over stdio: `initialize`, `attach {pid}`, `setBreakpoints` on `lib.rs`'s marked line, `configurationDone`. Reports whether the breakpoint was verified at once or pending, and any `breakpoint` event that resolved it later. |
| C | lldb-dap's `stopped` (reason `breakpoint`); `stackTrace` / `scopes` / `variables`; the Rust locals `k`, `factor`, `total` checked against 5 / 10 / 60. |
| E | While lldb holds the whole process stopped: a debugpy `threads` request, waited on for 3 s; then lldb's breakpoint is cleared and the process continued, and the time debugpy's answer arrives is measured. |
| D | debugpy: a breakpoint on `main.py`'s marked line, its `stopped`, its locals (`total` = 60). While Python is stopped, an lldb-dap `threads` request is timed too. |
| F | lldb-dap `disconnect {terminateDebuggee: false}` **first**, then debugpy `continue` + `disconnect {terminateDebuggee: false}`; the app must still be alive, with `TracerPid` 0, and still printing ticks. |

Every DAP message is written to `/work/trace-<run>.jsonl` inside the
container (gone with it); pass `--trace` to `dap_proof.py` yourself to
keep one.

A third run, **formatters**, repeats **early** with rustc's LLDB
formatters loaded through lldb-dap's `attach` `initCommands` (`command
script import "$(rustc --print sysroot)/lib/rustlib/etc/lldb_lookup.py"`,
which is all `rust-lldb` does), so a `Vec` shows its elements.

## Expected output (excerpt)

From a run on 2026-12-18 (podman on an arm64 Mac, `lldb-dap-23` 23.1.8
from apt.llvm.org, debugpy 1.8.23, maturin 1.16.0, pyo3 0.25.1, rustc
1.100.1, Python 3.11.2):

```
==== run late: app with NATIVEDEMO_IMPORT_AFTER=15 under debugpy on 127.0.0.1:5678
PASS A debugpy: process event systemProcessId = 1006
PASS B lldb-dap: attach to pid 1006 answered (0.06s)
INFO B lldb-dap: lib.rs:16 at first: verified=False line=16 message=None id=1
INFO B lldb-dap: breakpoint event at 13.09s: reason=changed verified=True line=16
INFO B lldb-dap: the .rs breakpoint was pending, then resolved by a breakpoint event
PASS C rust: lldb-dap stopped on the lib.rs breakpoint
INFO C rust: frame nativedemo::add_scaled  /work/nativedemo/src/lib.rs:16
INFO C rust: frame nativedemo::__pyfunction_add_scaled  /work/nativedemo/src/lib.rs:9
INFO C rust: locals: xs=alloc::vec::Vec<long, alloc::alloc::Global>, k=5, factor=10, total=60
PASS C rust: k = '5' (want 5)
PASS C rust: factor = '10' (want 10)
PASS C rust: total = '60' (want 60)
INFO E frozen: debugpy `threads` sent while lldb holds the process: NO answer in 3s
INFO E frozen: debuggee state while stopped: t (tracing stop)
PASS E frozen: debugpy answered the held `threads` after lldb continued
INFO E frozen: answer 0.00s after continue, 3.01s after it was sent; 1 threads; success=True
PASS D python: debugpy stopped on the main.py breakpoint
INFO D python: locals: k=5, n=2, total=60, xs=[1, 2, 3]
INFO D python: lldb-dap `threads` while debugpy holds the main thread: answered in 0.00s, 5 threads
PASS F detach: lldb-dap disconnect (terminateDebuggee false) in 0.11s
PASS F detach: app alive and untraced after lldb detach (TracerPid 0)
PASS F detach: debugpy disconnect (terminateDebuggee false)
PASS F detach: app still printing: 3 new ticks in 3.5s, last 'tick 5: add_scaled([1, 2, 3], 5) = 60'
RESULT: PASS
...
==== run formatters: ...
INFO C rust: xs expanded: [0]=1, [1]=2, [2]=3
INFO C rust: locals: xs=size=3, k=5, factor=10, total=60
...
ALL PASS (adapter /usr/bin/lldb-dap-23)
```

## What it taught (for the product)

- **The two debuggers coexist.** lldb ptrace-attaches to the interpreter
  pid that debugpy's `process` event names; both sessions work, and
  detaching lldb first, then debugpy, leaves the app running untraced.
- **While lldb holds the process, debugpy is mute, not dead.** Every
  thread of the debuggee (pydevd's included) is in a ptrace stop, so a
  debugpy request forwarded to it gets no answer; the TCP connection to
  debugpy's adapter (a separate process) stays up, and the held request
  is answered the moment lldb continues. A client must not treat a
  debugpy timeout during a native stop as a dropped connection.
- **The reverse is fine:** while debugpy holds the Python main thread,
  lldb-dap answers at once (the process is running from lldb's view).
- **A pending `.rs` breakpoint:** lldb-dap 23 reports `verified: false`
  until the extension loads, then a `breakpoint` event (`changed`,
  `verified: true`). Bookworm's `lldb-vscode-14` (`--lldb debian`) also
  stops on it, but its `changed` event still says `verified: false` -
  do not rely on that flag with the old adapter.
- **Without rustc's formatters, lldb shows a `Vec` as `buf` / `len`.**
  Loading `lldb_lookup.py` in `initCommands` gives `size=3` and the
  elements.
- **Never probe debugpy's `--listen` port by connecting.** Its adapter
  serves the first client that connects; a probe that connects and hangs
  up takes that slot and the real client's `initialize` is never
  answered (checked on its own: no probe, answered at once; one probe,
  no answer in 8 s). This script waits on `/proc/net/tcp` for LISTEN
  instead.

## The real-binary check: `real-kludge.sh`

The proof above drives the adapters with a script. `real-kludge.sh`
drives **Kludge itself**: the debug `issei` and `kludge` of this
checkout, built in the container, over a work-shaped project
(`acme/api`, a Python app with its own venv, and `acme/nativedemo`, a
pyo3 crate built into that venv by `maturin develop`; a gitops folder
with `dit`). The scenario `native_real` (kludge-core
`tests/scenarios/native_real.rs`, `#[ignore]`, run only through this
script) starts `kludge debug --project acme --env dit` in a pseudo-
terminal and presses the keys a person would:

```sh
products/kludge/tests/native-debug/real-kludge.sh                  # --case attach
products/kludge/tests/native-debug/real-kludge.sh --case blocked   # no CAP_SYS_PTRACE, Yama scope 1
products/kludge/tests/native-debug/real-kludge.sh --case install   # lldb-dap absent, a stand-in brew
KLUDGE_NATIVE_CACHE=1 products/kludge/tests/native-debug/real-kludge.sh --case all
```

`KLUDGE_NATIVE_CACHE=1` keeps the crates and the build in two podman
volumes (`kludge-native-cargo`, `kludge-native-target`; `podman volume
rm` them when done); without it each run builds cold (about 15 minutes
on an arm64 Mac). On aarch64 the script sets `CFLAGS=-flax-vector-conversions`
for the vendored sqlite-vec's NEON code under gcc.

**Case attach** (two tests). C: both attached, a `.rs` breakpoint hit,
then the pane closed while Rust is stopped - the app's processes gone,
no lldb left. Then the walk, each screen printed under `==== <step>`:

| Step | What the screen shows (run of 2026-12-18) |
|---|---|
| 1 | `acme  1 api [attached + native]`; the app's `TracerPid` is `lldb-server-23.1.8 gdbserver` |
| 2a-2b | `F9` on `lib.rs:30`, then `rust: breakpoint :30 resolved`; the hit: `1 api [stopped: rust]`, status `api stopped in rust - python is paused while rust is stopped (F5 continues)`, stack `0 nativedemo::describe lib.rs:30` |
| 2c | Locals with rustc's formatters: `label :alloc::string::String = "tick-3"`, `greeting :alloc::string::String = "tick-3: ...`, `doubled` a Vec that expands |
| 3 | `F5`: `[attached + native]`, the ticks go on |
| 4a-4c | `F9` on `main.py:37`, the hit `[stopped: python]`, locals `label :str = 'tick-3'`, `n :int = 3`, `xs :list = [3, 4, 5]`; `F5` |
| 5a-5d | `<leader> d h` pauses Python, again pauses Rust, `F5` runs |
| 6a-6b | `<leader> d m`: `rust debugger off for api (python debugging carries on) - <leader> d m attaches it again`; again: `[attached + native]` |
| 7a-7c | Stopped in Rust; `<leader> d m` there: `[attached]`, the app runs on, no `stopped at line`; on again, the breakpoint hits |
| 8a-8b | `<leader> d q` while stopped in Rust: `[stopped]`, `debug acme: apps stopped, .env files restored`; no app process, no lldb |
| quit | client exit 0, the tty back to echo + canonical |

**Case blocked**: the container without `CAP_SYS_PTRACE`, Yama's
`ptrace_scope` shown as 1 (a file bound over the proc entry; the VM's
own setting is never changed). Seen: `1 api [attached + native off]`,
the line ``api: rust debugging is off: kernel.yama.ptrace_scope is 1,
which stops a debugger attaching to a process it did not start - run
`sudo sysctl kernel.yama.ptrace_scope=0` ...``, `TracerPid` 0; then a
Python breakpoint still hits (`[stopped: python]`, its locals) and `F5`
runs on; nothing left after.

**Case install**: lldb is removed; a stand-in `brew` on the scratch
`PATH` installs it through apt when Kludge runs `brew install lldb`.
Seen: `[attached + native...]` and `api: installing lldb-dap for rust
debugging: brew install lldb (...; python debugging carries on; ...)`,
then the whole walk of case attach passes on the installed adapter.

What the check found and fixed: a stop while lldb held the app could
leave `lldb-dap` behind (the stop order is now lldb first); a stale
`stopped at line N` after `<leader> d m` in Rust; and Issei onboarding
the crate folder as an app of its own, which made pre-flight refuse the
whole launch (Issei 7.4.0's fix).

## Where lldb-dap comes from

- Linux: `lldb-N` from apt.llvm.org ships `/usr/bin/lldb-dap-N`;
  Debian bookworm's own `lldb` (14) ships only `lldb-vscode-14`.
- Homebrew (checked 2026-12-18 against formulae.brew.sh and the bottles):
  `lldb-dap` is in the **`lldb`** formula (23.1.7), split out of `llvm`
  ("LLD and LLDB are now provided in separate formulae"); the `llvm`
  23 and `llvm@20` bottles carry no lldb at all. `lldb` is keg-only on
  macOS (`provided_by_macos`): `/opt/homebrew/opt/lldb/bin/lldb-dap`
  (Intel `/usr/local/opt/lldb/bin/lldb-dap`), not on `PATH`. On Linux
  that reason does not apply, so it is linked:
  `/home/linuxbrew/.linuxbrew/bin/lldb-dap`. An older install from
  before the split may still have `opt/llvm/bin/lldb-dap`.
- There is no `lldb-dap` crate on crates.io.
