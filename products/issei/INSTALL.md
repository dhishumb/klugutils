# Installing issei

## From source (the usual path)

Needs a Rust toolchain (<https://rustup.rs>, stable ≥ 1.91) and a C
compiler (Xcode's command line tools, `build-essential`): SQLite and
the sqlite-vec extension are compiled in.

```sh
git clone https://github.com/dhishumb/issei.git && cd issei
git checkout v7.0.0             # optional: pin to the latest tagged release
./scripts/install.sh            # builds release + installs to ~/.local/bin/issei
```

To upgrade to a newer release:

```sh
git fetch --tags && git checkout v7.0.0
./scripts/install.sh --upgrade  # replaces only the binary
issei --version                 # → issei 7.0.0
```

Each release's CHANGELOG entry has an *Upgrading* line saying whether
anything has to be run afterwards; the store upgrades itself when it is
opened.

Moving the store from `~/.config/issei` into klugutils' layout
(`./scripts/install.sh --migrate`) ended with klugutils tag
`last-migrate`. `--migrate` now refuses at once, and every install mode
refuses, changing nothing, while the old folder is a real folder and
`~/.klugutils/data/issei` is missing (`ISSEI_HOME` unset). Either says:

```
issei: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.
```

An upgrade never leaves the issei you have worse off. The installer
stages the new binary as `issei.new`, signs it, and has *it* check the
store before anything changes (`issei store check`): it reads the store
key in the foreground (the one Keychain prompt, *Always Allow*),
dry-runs the migration on a scratch copy, prints what the first open
will do, and refuses while a TUI or a launch of the old build has the
store open (quit it or let it finish, then run the install again). Only
then is the binary swapped, by rename, so a running issei keeps its own
file; the previous one stays as `issei.prev`. The first open keeps the
store as it was at `issei.db.pre-<version>` (encrypted under the same
key; the last two stay) before it migrates, and the 2.0 migration keeps
the plaintext itself as `issei.db.rollback-1x` until `issei doctor
--apply` has passed (the installer's last step; it deletes the copy with
one line; so does `issei doctor` typed at a terminal, while `doctor
--json` only reports it).
If that check fails, the previous binary is put back and so is the
plaintext, the encrypted store the new issei made stays as
`issei.db.failed-<version>` for a look, and the installer says why: you
are where you started.

The installer signs the binary with a self-signed identity it creates
once, `issei-codesign` (macOS asks for your password to trust it). The
store is encrypted and its key is a password in your login keychain:
the first `issei` makes it (one Keychain prompt, *Always Allow*), and a
2.0 upgrade of an older store migrates it in place and deletes the
plaintext file. Every build is a new binary to the Keychain (a
self-signed identity has no team ID, so the item goes by the binary's
hash), so each install or upgrade gets that one prompt; the installer
takes it by opening the store once in the foreground at the end
(`issei doctor --apply`), and `issei store unlock` does the same by
hand. Over SSH, or with the keychain locked, issei does not open the
store.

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

## On Linux

The same `./scripts/install.sh`, into `~/.local/bin`, with no code
signing. It needs:

- **a Secret Service** for the store key: gnome-keyring
  (`--components=secrets`) unlocked at login through PAM (on Arch with
  `ly`: `auth optional pam_gnome_keyring.so` and `session optional
  pam_gnome_keyring.so auto_start` in `/etc/pam.d/ly`), or KeePassXC's.
  Without one the installer's store check says `no Secret Service (start
  gnome-keyring); the store stays closed` and nothing is installed;
- **`lsof`** for debug mode (`pacman -S lsof`, `apt install lsof`);
  the installer warns when it is missing;
- an X11 session for `y` (copy the log).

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
- kludge, if you use it: its repo index and its `[[agents]]` are read
  through the `kludge` CLI on `PATH` (`kg roots`, `kg search` with the
  query on stdin, `config export`), never from its encrypted store
  (kludge 7.x), whose key issei never holds. Never required; a kludge
  whose own Keychain refused is reported in kludge's words.

## Where things live

`~/.klugutils/data/issei/` (the store moved there from `~/.config/issei/`
or `$XDG_CONFIG_HOME/issei`; moving it ended with klugutils tag
`last-migrate`); `ISSEI_HOME` overrides it. Issei never looks in the old
folder to find its store: on a Mac whose store was never moved it starts
on an empty new folder and says, once, where the old one is (the
installer refuses there: check out klugutils tag `last-migrate`, run
`./klug update` there, then come back to main):

| Path | What |
|---|---|
| `issei.db` | the store (SQLCipher; the key is in the login keychain, or the Secret Service on Linux): settings, projects, apps, env values, run history, stories, branches, agent transcripts |
| `issei.db.pre-<version>` | the store as it was before that release first changed it, encrypted under the same key; the last two are kept |
| `issei.db.rollback-1x` | the plaintext store from before the 2.0 migration, kept until `issei doctor --apply` (or `doctor` at a terminal) has seen the new issei open the encrypted one (then deleted); `store check` and `doctor --json` only name it |
| `issei.db.failed-<version>` | an encrypted store the installer set aside when its check failed after the migration; the plaintext went back in its place |
| `db-key.age`, `db-key.age.recipient` | the store key sealed to your recovery key (`~/.klugutils/recovery.pub`; from `pluck recovery create`), for `issei store recover` on another Mac |
| `launch/<project>.json` | last generated debug attach config |
| `logs/issei.log` | the tool's own log |
| `tmp/` | editor round-trip files (deleted after each) |

## Moving to another Mac

Migration Assistant carries the login keychain across, and with it the
store key. For a fresh Mac, either `issei store export ~/issei.export`
here (a passphrase, asked twice) and `issei store import ~/issei.export`
there (`--rewrite /Users/old=/Users/new` when your home moved;
`--replace` if issei already has data there), or copy the store folder
across and run `issei store recover` with the recovery secret that
`pluck recovery create` showed you once.

## Troubleshooting

- **"the store is encrypted but this Mac's Keychain has no key for it"**
  — the key is gone (a new Mac, a reset keychain): `issei store
  recover` with the recovery secret, or `issei store import` an export.
- **"this build of issei is not yet allowed to read the store key from
  the Keychain … run once in a terminal: issei store unlock"** — a
  program (Pluck) called a rebuilt issei before anyone answered its
  Keychain prompt (a `--json` call never raises the dialog). Run `issei
  store unlock` in a terminal and answer *Always Allow* once.
- **"the login keychain is locked, so the store key cannot be read"** —
  unlock it (log in, or `security unlock-keychain`) and run issei again.
- **"the store is in use by the issei TUI (pid N) …"** (or a launch) —
  a store migration never runs under a running issei. Quit that TUI or
  let the launch finish, then run issei (or the install) again; nothing
  was changed.
- **"nothing was installed: the issei you have is untouched"** — the
  new build's `store check` said what stands in the way (the lines
  above it); fix that and run the install again.
- **`store check` or `doctor` names a rollback copy** (`rollback copy:
  …/issei.db.rollback-1x`) — an install was interrupted between the
  migration and its last check. Run `issei doctor --apply` (or `issei
  doctor` at a terminal): it deletes the plaintext copy once this issei
  has opened the store. `doctor --json` and `store check` only report
  it; nothing deletes it silently.
- **"the previous one is back … The store is back to the plaintext it
  was"** — the new issei migrated the store but failed its check right
  after; everything is as before the install, and
  `issei.db.failed-<version>` is the encrypted store it made. `issei.new
  store check` says what is wrong.
- **The Keychain asks every time issei starts** — answer *Always Allow*
  (not *Allow*) once per build; if it keeps asking for the same binary,
  run `./scripts/install.sh --upgrade` (without `ISSEI_SKIP_CODESIGN`).

- **`issei` not found** — add `~/.local/bin` to `PATH`.
- **"another issei (pid N) has the store open"** — one TUI per store.
  Quit the other one; a stale lock from a dead process is reclaimed
  automatically.
- **A crashed run left `.env` files behind** — `issei restore` puts the
  originals back (the TUI offers the same on its next start). The
  originals sit beside them as `.env.issei.bak`. A launch that finds one
  puts the original back first by itself; one it cannot place (a launch
  still going, or a backup no run claims) stops with a line saying so,
  and touches neither file.
- **Pre-flight says `python app: no venv found…`** — run `uv sync` in
  the project (or make a venv and install into it) where the command
  runs or above it up to the project root, or name one: `issei app set
  <project> <app> --venv <path>`. issei then runs the app's commands in
  it, as `source bin/activate` would, and pre-flight shows `venv: <path>
  (found in <dir>)`.
- **An app dies with `ModuleNotFoundError`** — the fail reason says which
  venv it ran in (or `no venv`), which `python` its PATH found, and the
  `--venv` setting that points it at the right one.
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
