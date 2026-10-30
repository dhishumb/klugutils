# Installing issei

## From source (the usual path)

Needs a Rust toolchain (<https://rustup.rs>, stable ≥ 1.91) and a C
compiler (Xcode's command line tools, `build-essential`): SQLite and
the sqlite-vec extension are compiled in.

```sh
git clone https://github.com/dhishumb/issei.git && cd issei
git checkout v1.3.1             # optional: pin to the latest tagged release
./scripts/install.sh            # builds release + installs to ~/.local/bin/issei
```

To upgrade to a newer release:

```sh
git fetch --tags && git checkout v1.3.1
./scripts/install.sh --upgrade  # replaces only the binary
issei --version                 # → issei 1.3.1
```

Each release's CHANGELOG entry has an *Upgrading* line saying whether
anything has to be run afterwards; the store upgrades itself when it is
opened.

`PREFIX=/usr/local ./scripts/install.sh` installs elsewhere;
`SKIP_BUILD=1` reuses an existing `target/release/issei`.

The install ends with `issei doctor --apply`: it asks the local model
servers (aalpaca on 11435, Ollama on 11434) for their models, looks the
ACP command up on `PATH` (`copilot` of `copilot --acp`), and looks for
kludge's store. On a work machine with no local server and Copilot
installed it sets *work: agent* to `acp`, so starting the agent never
waits on servers that are not there; at home with a server and no
Copilot it sets `local`. A setting you made yourself is never changed,
only checked (`issei doctor` any time; the TUI's Settings tab too).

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

## What the work half needs

All optional; issei says in place what is missing.

- `git` on `PATH` (branches, clones). Credentials come from your git
  setup; issei never prompts for them (`GIT_TERMINAL_PROMPT=0`), so a
  clone that needs a password fails fast instead of hanging.
- A model. Locally, a server on the Ollama chat wire: aalpaca on
  `127.0.0.1:11435` or Ollama on `11434` (*work: local servers*, tried
  in that order; `ollama pull qwen3:30b-a3b` gives Ollama a model that
  can use tools). On a machine without one, the GitHub Copilot CLI:

  ```sh
  brew install copilot-cli      # then `copilot login` once
  ```

  issei starts it as `copilot --acp` (*work: agent command*; `gemini
  --acp` and `codex-acp` speak the same protocol). The agent brings its
  own model access; issei holds no model keys. Claude is not an option.
- Jira: an API token (Cloud: id.atlassian.com → API tokens, with your
  email as *jira user*) or a Data Center personal access token (*jira
  auth* = `bearer`). Without one, stories are pasted into your editor.
- kludge, if you use it: `~/.kludge/kludge.db` is read for its repo
  index. Never required.

## Where things live

`~/.config/issei/` (override with `ISSEI_HOME`):

| Path | What |
|---|---|
| `issei.db` | the store: settings, projects, apps, env values, run history, stories, branches, agent transcripts |
| `launch/<project>.json` | last generated debug attach config |
| `logs/issei.log` | the tool's own log |
| `tmp/` | editor round-trip files (deleted after each) |

## Troubleshooting

- **`issei` not found** — add `~/.local/bin` to `PATH`.
- **"another issei (pid N) has the store open"** — one TUI per store.
  Quit the other one; a stale lock from a dead process is reclaimed
  automatically.
- **A crashed run left `.env` files behind** — `issei restore` puts the
  originals back (the TUI offers the same on its next start). The
  originals sit beside them as `.env.issei.bak`.
- **Pre-flight says a port is in use** — something else listens on it;
  change the value on the Env tab or stop the other process.
- **Debug attach fails for a `vite` / `next` app** — the inspector went
  through `NODE_OPTIONS` and the package manager grabbed the port. Set a
  direct debug command on the Apps tab (the *debug* field), e.g.
  `node --inspect=127.0.0.1:{debug_port} node_modules/vite/bin/vite.js`.
- **lldb attach refused on macOS** — allow Developer Tools access when
  prompted (or `DevToolsSecurity -enable`), or turn on *rust launch
  fallback* in Settings.
- **The editor opens but the grid never updates** — GUI editors must
  block until you close the file: `code --wait`, `cursor --wait`. Set the
  editor args in Settings (default `--wait {files}` for `code`).
- **"no local model (aalpaca: not answering …; ollama: not answering …)"**
  — neither server is up; start one, or let `auto` fall through to the
  ACP command (that line is followed by what it tries next).
- **"ollama: has no `x` (it lists …)"** — *work: local model* names a
  model the server does not have; pull it or clear the setting.
- **"agent `copilot` is not on PATH"** — install it (above) or change
  *work: agent command* in Settings; issei runs the agent with the same
  `PATH` as the shell you started it from.
- **"the agent wants you to log in first"** — run the agent's own CLI
  once outside issei (`copilot login`) and log in.
- **"token endpoint answered 401 (invalid_client …)"** — the *token:
  client id* / *client secret* are not what the endpoint expects;
  *token: extra* adds any field it wants beyond the standard ones
  (`grant_type=…` there replaces the client credentials one).
- **"the story API refused the token (HTTP 401)"** — the token endpoint
  answered but the API does not take its token: check *token: scope* /
  *audience*, and that *work: story api url* is the right service.
- **"Jira refused the credentials (HTTP 401)"** — Cloud needs *jira auth*
  `basic` with your email and an API token; Data Center needs `bearer`
  with a PAT. A URL from another site than *jira url* is fetched from
  that site.
- **"has N uncommitted change(s)"** on `b` — issei never stashes for you;
  commit or stash, then press `b` again.
