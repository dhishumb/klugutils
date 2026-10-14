# issei

一斉 — "all at once".

One place for every project's `local` / `dev` / `qa` / `prod` env values,
and a launcher that brings a set of apps up together or not at all.

- **Onboard** a repo by path: issei finds its apps (Node, Python/uv, Rust,
  Locust) and env samples and creates blank skeletons for all four envs.
- **Edit** values in a grid (keys × envs), in your editor, or across many
  projects at once; re-sync from the sample when it changes; lint for
  blanks, drift and duplicate ports.
- **Launch** any set of apps with one env in run, debug or test mode. Every
  service must open its port; if one fails, everything is torn down and
  your original `.env` files are put back.
- **Debug** with any editor: apps start with inspector / debugpy listeners
  and issei writes `attach` entries into `.vscode/launch.json` (VS Code and
  nvim-dap both read it).

## Install

```sh
git clone https://github.com/dhishumb/issei.git && cd issei
./scripts/install.sh            # cargo build --release → ~/.local/bin/issei
./scripts/install.sh --upgrade  # after git pull
```

See [INSTALL.md](INSTALL.md) for the tarball path and troubleshooting.

## Status

Under construction; see [CHANGELOG.md](CHANGELOG.md).
