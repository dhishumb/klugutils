# Installing issei

## From source (the usual path)

Needs a Rust toolchain (<https://rustup.rs>, stable ≥ 1.91).

```sh
git clone https://github.com/dhishumb/issei.git && cd issei
./scripts/install.sh            # builds release + installs to ~/.local/bin/issei
```

After a `git pull`:

```sh
./scripts/install.sh --upgrade  # replaces only the binary
```

`PREFIX=/usr/local ./scripts/install.sh` installs elsewhere;
`SKIP_BUILD=1` reuses an existing `target/release/issei`.

## From a release tarball (no Rust toolchain)

Someone with the toolchain runs `./scripts/release.sh`, which produces
`dist/issei-<version>-<triple>.tar.gz` (+ `.sha256`). On the target
machine:

```sh
shasum -a 256 -c issei-<version>-<triple>.tar.gz.sha256
tar xzf issei-<version>-<triple>.tar.gz
cd issei-<version>-<triple>
ISSEI_BIN=./issei ./scripts/install.sh
```

The tarball is single-platform (the host triple of whoever built it).

## What the apps need

issei runs the project's own tools; it installs nothing:

- Node apps: the package manager implied by the lockfile (`npm`, `pnpm`,
  `yarn`, `bun`) and `node` on `PATH`.
- Python apps: `uv`. Debug mode adds `debugpy` through
  `uv run --with debugpy`, which downloads it once.
- Rust apps: `cargo`. Debug mode attaches `codelldb` / lldb by pid.
- Locust: `locust` (via `uv run` when a `pyproject.toml` is near).

## Where things live

`~/.config/issei/` (override with `ISSEI_HOME`):

| Path | What |
|---|---|
| `issei.db` | the store: settings, projects, apps, env values, run history |
| `launch/<project>.json` | last generated debug attach config |
| `logs/issei.log` | the tool's own log |

## Troubleshooting

- **`issei` not found** — add `~/.local/bin` to `PATH`.
- **"another issei (pid N) has the store open"** — one TUI per store.
  Quit the other one; a stale lock from a dead process is reclaimed
  automatically.
- **A crashed run left `.env` files behind** — `issei restore` puts the
  originals back (the TUI offers the same on its next start). The
  originals sit beside them as `.env.issei.bak`.
- **Pre-flight says a port is in use** — something else listens on it;
  change the value in the Env grid or stop the other process.
- **Debug attach fails for a `vite` / `next` app** — the inspector went
  through `NODE_OPTIONS` and the package manager grabbed the port. Set a
  direct debug command in the Project view (`e` on *debug*), e.g.
  `node --inspect=127.0.0.1:{debug_port} node_modules/vite/bin/vite.js`.
- **lldb attach refused on macOS** — allow Developer Tools access when
  prompted (or `DevToolsSecurity -enable`), or turn on *rust launch
  fallback* in Settings.
- **The editor opens but the grid never updates** — GUI editors must
  block until you close the file: `code --wait`, `cursor --wait`. Set the
  editor args in Settings (default `--wait {files}` for `code`).
