# Testing Pluck

Three layers, cheapest first:

1. **Unit tests** next to the code (`#[cfg(test)] mod tests`): parsing,
   the rules each source keeps, `ply run`'s arguments, git's.
2. **Integration tests** in `tests/*.rs`: `cli_roundtrip.rs` (macOS, a
   real daemon, `--ignored`), `keychain_scratch.rs` (`--ignored`),
   `no_display.rs` (Linux).
3. **Scenarios**: Pluck as the user drives it, end to end, against the
   real programs it drives. Two tiers:
   - **Tier A, the panel** (`src/scenarios/`): the real `PluckApp`
     headless (egui with no window), fed keys and text one frame at a
     time, its screen read back as text. The sources are the real ones
     over a scratch folder: the debug `ply` and `plyd` of this
     workspace (a scratch daemon, stand-in windows), the debug `issei`
     with a fixture project, the real `git` against temp repositories
     with local bare remotes. Only what would reach the desktop or the
     network is a recording stand-in on the scratch `PATH`: `gh`,
     `kludge`, `yoink`, `open`, `osascript`, the browser.
   - **Tier B, the CLI** (`tests/scenarios/`): the real `pluck` binary
     as a process in a scratch folder: `--version`, usage errors,
     `keys --json`, `status`, `daemon status`, `doctor` with no daemon;
     on Linux the daemon with no display (exit 75 by hand, a wait
     under its unit).

## The rule

**Every bug the user reports gets a scenario that fails before the fix
and passes after it, in the same change.** If no scenario can show it
(it needs a real window, a real hotkey, the Keychain, the network), say
so in the change and add the closest unit test.

Show the "fails before" by breaking the fix on purpose, running the
scenario, quoting its failure line in the report, and putting the fix
back.

## Running them

```sh
cargo test scenarios                  # Tier A (~25 s warm, 4 at once)
cargo test scenarios::folders         # one file
cargo test --test scenarios           # Tier B
cargo test                            # everything, both tiers included
```

Both tiers are part of `cargo test`. The first run builds the debug
`ply`, `plyd` and `issei` into their own `target/` folders (a minute or
two, once).

| Variable | Does |
| --- | --- |
| `PLUCK_SCENARIO_JOBS=<n>` | How many scenarios run at once (default 4) |
| `PLUCK_SCENARIO_KEEP=1` | Keep every scratch folder (a failed scenario's is always kept, and its path printed) |
| `PLUCK_SCENARIO_PLY`, `_PLYD`, `_ISSEI` | Drive other builds of those (debug builds only) |

## How a Tier A scenario runs

`scenario! { fn name(sc) { … } }` makes a test that:

1. makes a scratch folder (`lsc-<pid>-<n>` under the temp dir:
   `home/`, `bin/` first on `PATH`, `pluck/` as `PLUCK_HOME`, `ply/`,
   `issei/`, `calls/`, a scratch global git config);
2. runs the test again **in a child process** of the test binary
   (`klug_scenario::child`) whose environment is the scratch one and
   nothing else, so `HOME`, `PATH` and every product's variables are
   the scratch folder's;
3. in the child: the body, then `ply daemon stop --force`;
4. in the parent: fails if the child failed (its output, the scratch
   folder kept), if anything was recorded in `calls/FORBIDDEN`, or if
   any process naming the folder is still running 5 s later.

The body gets `sc: &mut Sc` (`src/scenarios/common.rs`):

| | |
| --- | --- |
| `sc.panel()` | the real panel over the scratch registry (`Registry::in_dir`: only the tools in `bin/`) |
| `sc.start_ply()` | the scratch `plyd`; `sc.ls()`, `panes(&ls)`, `sc.ply_run(…)` |
| `Window::open(sc, "work")` | a stand-in Ply window attached to `work`, focused (`window.focus(true)` again later) |
| `sc.shop(makefile)` | the fixture project, onboarded by the real `issei` |
| `sc.repo("src/alpha")` | a git repository with one commit, pushed to a bare `origin` |
| `sc.stand_in(name, sh)` | a recording program on `PATH`; `sc.calls(name)` its argument lists |

and the panel, `p` (`src/app/scenario.rs`):

| | |
| --- | --- |
| `p.summon()`, `p.send(Event::ShowIssei)` | what the hotkey and `pluck show` send |
| `p.key(Key::Enter)`, `p.ctrl(Key::K)`, `p.shift(…)`, `p.type_text("…")` | input, one frame each |
| `p.select("text")` | the arrows until the highlighted row holds it |
| `p.wait_text("…")`, `p.wait("what", \|s\| …)`, `p.wait_said("…")` | frames until it holds (20 s), else the screen, every footer message and every footer drawn |
| `p.screen()` | `header`, `body` (one line per row, a row's parts two spaces apart), `footer`, `selected`, `visible`, `dump()` |

No fixed sleeps: wait on what the screen, `ply ls` or a file says.

## What a scenario is kept from

- **Windows and the desktop.** The panel never opens a window (egui
  with no event loop); Ply runs `--no-window` (`PLUCK_PLY_NO_WINDOW=1`);
  windows are stand-ins speaking Ply's protocol. In test builds a
  scenario's child never runs `/usr/bin/open`, `osascript`, `xdg-open`
  or another copy of itself (`command::guarded`): the call is recorded
  in `calls/FORBIDDEN` and the scenario fails. So **Settings** is never
  opened from a scenario (it is its own program).
- **The user's data.** Every product's home is in the folder; the
  store key is the unit tests' fixed key (no Keychain, not even a
  read); git's global and system config are scratch files.
- **The network.** `gh` is a stand-in; remotes are local bare
  repositories or a loopback server.
- **The user's processes.** Nothing is signalled but what the scenario
  started. Never press `Enter` in Processes (it ends a real process).

## Adding one

1. Pick the file by area (`make.rs`, `tabs.rs`, `folders.rs`,
   `native.rs`, `basics.rs`) or start one (`mod <name>;` in `src/scenarios/mod.rs`).
2. Name it for the behaviour it protects, and say in its doc comment
   which report or release it protects.
3. Build the world (`sc.repo`, `sc.shop`, `sc.start_ply`, stand-ins),
   drive the panel by keys, wait on what shows, assert on the screen
   and on the world (`git`, `ply ls --json`, recorded calls).
4. Run it, then break the fix it protects and watch it fail.

## Not covered

A real window (sizes, focus, the tuck-away), real global hotkeys, the
clipboard, the Keychain, Linux under X11 (the Linux Tier B scenarios
build only where `libdbus-1-dev` is installed), a real `gh` and
GitHub.
