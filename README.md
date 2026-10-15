# issei

一斉 — "all at once".

One place for every project's `local` / `dev` / `qa` / `prod` env values,
and a launcher that brings a set of apps up together or not at all.

```
 issei   1 apps   2 env   3 debug   4 run   │  5 lint   6 settings   7 logs
┌ projects ────────┐┌ payments — apps ───────────────────────────────────────┐
│▾ payments      2 ││    app      kind    role     dir       port       run  │
│    api         │ ││on  api      python  service  api       PORT=8000  uv … │
│    web         │ ││on  web      node    service  web       PORT=3000  npm …│
│▸ billing       3 ││                                                        │
```

The projects list is always on the left; the tabs on its right belong to
the selected project (apps, env, debug, run). Lint, settings and logs are
global.

- **Onboard** a repo from inside the TUI: `a` opens a directory browser
  (it starts where you launched issei, or where you left it), each
  directory shows what issei sees in it (`git node py rust locust`) and
  whether it is stored already, `..` or `h` goes up, `~` jumps home, `s`
  lists every repo under the current tree, Enter picks one, `?` lists
  the keys. issei finds its apps (Node, Python/uv, Rust,
  Locust; monorepos included) and their env samples, proposes run / test /
  debug commands and the port key, and seeds blank skeletons for all four
  envs. A filled-in `.env` already in the app directory becomes its
  local env. Nothing is written into the repo.
- **Edit** values in a grid (keys × envs), in your own editor, or one key
  across many apps at once. `c` copies a column (dev → qa, then change
  what differs); `I` imports a `.env`-style file from anywhere into the
  current column, merging over what is there. Secrets (by key name, or
  `#` to mark one) are masked until you press `*`, while editing too. Re-sync when the sample changes. Lint for
  blanks, drift between envs or against the sample, and duplicate ports.
- **Launch** any set of apps with one env in run, debug or test mode.
  Pre-flight checks ports, required values and commands first. Every
  service must open its port, every task must exit 0; if one fails,
  everything is torn down and your original `.env` files are put back.
- **Debug** with any editor. Apps start with inspector / debugpy listeners
  (Rust binaries are built with symbols and exposed by pid), and issei
  writes `attach` entries into `.vscode/launch.json`. VS Code and nvim-dap
  both read that file.

## Install

```sh
git clone https://github.com/dhishumb/issei.git && cd issei
./scripts/install.sh            # cargo build --release → ~/.local/bin/issei
./scripts/install.sh --upgrade  # after git pull
```

See [INSTALL.md](INSTALL.md) for the tarball path and troubleshooting.

## Quick start

```sh
cd ~/src && issei               # the TUI; an empty store opens the browser right here
```

Everything is done from inside. The projects list on the left is a tree
(`j/k` walks projects and their apps, and the tabs follow the cursor);
`a` there browses for a repo to add, `d` removes one, `r` rescans. `Tab`
moves the keyboard between the list and the tab's content.

| Tab | What |
|---|---|
| **1 apps** | the project's apps and the selected app's commands, port key, sample, role |
| **2 env** | the selected app's keys × local / dev / qa / prod |
| **3 debug** | editor, debug ports, the selected app's debugger fields, the `launch.json` entries (`w` writes them now) |
| **4 run** | pick apps, env and mode; pre-flight; then the running set with its output |
| **5 lint** | hygiene findings across every project; Enter jumps to the cell |
| **6 settings** | everything else: timeouts, sample names, masking |

`?` shows the keys of the current tab. Plain keys only, no Alt/Ctrl
chords (except Ctrl-C to quit), so it works under zellij and tmux.

The same things exist as subcommands for scripts and CI-less automation:

```sh
issei add ~/src/payments        # scan + store without the TUI
issei import payments api --env qa secrets.env   # merge a file (or `-` for stdin) into one env
issei lint                      # env hygiene across every project; exit 1 on errors
issei launch payments --env local --mode run     # headless; Ctrl-C stops everything
issei restore                   # put back .env files a crashed run left behind
```

## How a launch works

1. The chosen env is rendered as `.env` into each app's directory. An
   existing `.env` is moved to `.env.issei.bak` first and the move is
   journaled in the store, so a crash can be undone (`issei restore`).
2. Every app starts in its own process group with the env injected into
   its environment as well (loaders that do not override existing vars
   see the same values).
3. Services are probed on their port; tasks must exit 0. When everything
   is up, the Run tab says *all up*.
4. The first failure, a `q`, or `x` in the Run tab sends SIGTERM to every
   group, SIGKILL after the grace period, then restores the `.env` files.

Commands are detected per app kind and editable on the Apps tab (debugger
commands on the Debug tab).
Placeholders: `{port}`, `{debug_port}`, `{env}`, `{app_dir}`, `{root}`,
`{target_dir}`. A leading `KEY=value` token sets an environment variable,
like `env`.

## Debugging from your editor

In debug mode issei starts:

| Kind | Listener | launch.json entry |
|---|---|---|
| Node (`node`, `nodemon`, `tsx`, `ts-node` scripts) | `--inspect=127.0.0.1:<port>` | `node` attach by port |
| Node (other scripts, e.g. `vite`) | `NODE_OPTIONS=--inspect=…` (warned) | `node` attach by port |
| Python (uv) | `uv run --with debugpy python -m debugpy --listen …` | `debugpy` attach by port |
| Rust | `cargo build` then the dev binary | `lldb` attach by pid |

Entries are named `pr: <app> (<env>)` plus a compound `pr: all (<env>)`;
a later run replaces only those and keeps your own. The Debug tab shows
the entries and `w` writes them before any run (an lldb entry then asks
the editor to pick the process), so the editor side is ready in advance. The same file works
in neovim:

```lua
require("dap.ext.vscode").load_launchjs(nil, {
  node = { "javascript", "typescript" },
  debugpy = { "python" },
  lldb = { "rust" },
})
```

On macOS, attaching lldb to a process needs Developer Tools access (the
one-time prompt, or `DevToolsSecurity -enable`). If attach is refused,
enable *rust launch fallback* in Settings to also get a `launch` entry.

## Where things live

`~/.config/issei/` (override with `ISSEI_HOME`):

| Path | What |
|---|---|
| `issei.db` | the store: settings, projects, apps, env values, run history |
| `launch/<project>.json` | the last generated attach configs |
| `logs/issei.log` | the tool's own log (`ISSEI_LOG=debug` for more) |

The store is a 0600 file in a 0700 directory and prod values sit in it in
plaintext; secrets are masked in the grid and never logged. Keep the
directory out of backups you would not trust with your `.env` files.

## Development

```sh
./scripts/check.sh                          # fmt, clippy, tests, then a fresh clone of HEAD is built and tested
git config core.hooksPath scripts/hooks     # once per clone: run it before every push
```

See [CLAUDE.md](CLAUDE.md) for the architecture and conventions, and
[CHANGELOG.md](CHANGELOG.md) for what changed.
