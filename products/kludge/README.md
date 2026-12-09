```
; ; ; ; ; ; ; ; ; ; ; ; ; ; ; ;
 ;   ;   ;   ;   ;   ;   ;   ;
  ; ;     ; ;     ; ;     ; ;
   ;       ;       ;       ;
    & & & &         & & & &
     &   &           &   &
      & &             & &
       &               &
        | | | | | | | |
         |   |   |   |
          | |     | |
           |       |
            : : : :
             :   :
              : :
               :
```

# `:(){:k|:l|:u|:d|:g|:e&};:`

kludge is a terminal workbench: one binary with a handful of independent
tools, one per tab, and a chat agent at the bottom that can drive any of
them. The name is on purpose.

> Built with [Claude](https://claude.ai). Most of the implementation work
> and a good part of these docs came from Claude pair-programming
> sessions.

kludge runs the way Emacs does. A long-lived **server** owns the state
(one database, one language server per project, one embedding model, one
chat conversation) and each terminal runs a thin **client** attached to
it. Ten terminals share all of that, and a session outlives the terminal
that started it: a crashed terminal re-attaches instead of starting over.

There is no tab bar by default. The window's last row is the status row:
`Space ? keys` on the left, the profile and the tab in front on the
right. Press `?` in any pane for the keys that work right there.

## Contents

- [The tabs](#the-tabs)
- [Install and upgrade](#install-and-upgrade)
- [A short tour](#a-short-tour)
- [Where things live](#where-things-live)
- [Finding your way](#finding-your-way)
- [Docs](#docs)
- [License](#license)

## The tabs

Reach a tab with `Space Space` and its letter, with a digit, or with
`Tab`. A tab is built the first time you visit it. Every key is listed in
[`docs/guides/keys.md`](docs/guides/keys.md), generated from the code.

- **Editor** (`e`): a vim-modal editor with splits, folding, syntax
  highlighting, language-server diagnostics and a step debugger. Guide:
  [editor.md](docs/guides/editor.md); keys: [Editor](docs/guides/keys.md#editor).
- **Git** (`g`): a lazygit-style browser for branches, status, log, pull
  requests and stashes, with a full-tab review view for diffs and staging.
  Guide: [git.md](docs/guides/git.md); keys: [Git](docs/guides/keys.md#git).
- **HTTP** (`h`): a Bruno-style client with collections, environments,
  history you can search, scripts and a runner for CI. Guide:
  [http.md](docs/guides/http.md); keys: [HTTP](docs/guides/keys.md#http).
- **Cloud** (`c`): Valkey, S3, DynamoDB, Vault and Lambda browsers over
  the active profile's credentials; read-only unless you allow writes.
  Guide: [cloud.md](docs/guides/cloud.md); keys: [Cloud](docs/guides/keys.md#cloud).
- **Notes** (`n`): markdown notes with links, backlinks and vector search,
  plus a browser for kludge's own database. Guides:
  [notes.md](docs/guides/notes.md), [db.md](docs/guides/db.md); keys:
  [Notes](docs/guides/keys.md#notes).
- **Settings** (`s`): the config documents as an editable grid, and the
  profiles (`KEY=value` sets for HTTP variables and for the environment
  kludge hands to what it spawns). Guides:
  [settings.md](docs/guides/settings.md),
  [profiles.md](docs/guides/profiles.md); keys:
  [Settings](docs/guides/keys.md#settings).
- **Files** (`f`): a three-pane explorer with previews and bulk file
  operations. Guide: [files.md](docs/guides/files.md); keys:
  [Files](docs/guides/keys.md#files).
- **Chat**: the pane at the bottom (`Space i` focuses it). It talks to
  local or hosted models, attaches the focused tab as context, answers
  "how do I..." questions from kludge's own docs and can run a coding
  agent loop. Guides: [chat.md](docs/guides/chat.md),
  [agents.md](docs/guides/agents.md), [coder.md](docs/guides/coder.md);
  keys: [Chat](docs/guides/keys.md#chat-when-focused).
- **Inline terminal**: a real shell in the chat slot (`Space s`), so you
  need not leave. Guide: [terminal.md](docs/guides/terminal.md); keys:
  [Terminal](docs/guides/keys.md#terminal-when-focused).

Search the whole workspace with `F3`, run any command from the palette
with `F4`; see [search.md](docs/guides/search.md).

## Install and upgrade

kludge builds and runs on macOS and Linux (see [Linux](#linux) below).
You need `git`, `bash` and a Rust toolchain (stable, 1.89 or later; install it with
[rustup](https://rustup.rs)). `ollama`, `gh`, `rg` and language servers
are optional and found on `$PATH`; the bundled embedding model needs no
server (`kludge fetch-models`).

### Install from a release

> **The supported way to install and upgrade is to [build from
> source](#build-from-source)** — clone, check out a tag, run
> `./scripts/install.sh`. Prebuilt tarballs stopped at v2.0.1; later
> versions are tags only.

Prebuilt binary, no Rust toolchain needed. Tarballs are attached to
each tagged release at
<https://github.com/dhishumb/kludge/releases> — built **locally by
the maintainer** for the platforms they have access to, then
uploaded manually. CI doesn't fan out builds (that costs runner
time on every tag), so the asset list per release reflects what
the maintainer ran `scripts/release.sh` against.

For step-by-step recipes including the **restricted-network /
air-gap install** (binary + bundled embedder, no runtime
`fetch-models` call), see [`INSTALL.md`](INSTALL.md).

Currently shipped:

| Triple                       | Hosts                                  |
| ---------------------------- | -------------------------------------- |
| `aarch64-apple-darwin`       | Apple Silicon Macs (M1 / M2 / M3 / …)  |

If your platform isn't on the release page (Linux, x86_64 macOS,
Windows, …), use the [build-from-source](#build-from-source) path
— it's still a one-liner once you have Rust.

```sh
# 1. Download + verify.
VERSION=2.0.1   # last release with prebuilt tarballs
TRIPLE=aarch64-apple-darwin
curl -L -O https://github.com/dhishumb/kludge/releases/download/v${VERSION}/kludge-${VERSION}-${TRIPLE}.tar.gz
curl -L -O https://github.com/dhishumb/kludge/releases/download/v${VERSION}/kludge-${VERSION}-${TRIPLE}.tar.gz.sha256
shasum -a 256 -c kludge-${VERSION}-${TRIPLE}.tar.gz.sha256

# 2. Extract.
tar xzf kludge-${VERSION}-${TRIPLE}.tar.gz
cd kludge-${VERSION}-${TRIPLE}

# 3. Install. Two modes — pick one:
KLUDGE_BIN=./kludge ./scripts/install.sh            # first-time install (prints next steps)
KLUDGE_BIN=./kludge ./scripts/install.sh --upgrade  # binary-only update
```

The install script puts `kludge` at `~/.local/bin/kludge` (no sudo),
plus `~/.local/bin/kl`, a symlink to it: `kl` attaches like `kludge`,
and `kl e` / `kl http` (any `<leader> <leader>` letter or tab name)
start the new session on that tab. Override with `PREFIX=/usr/local`.

Confirm:

```sh
kludge --version
# → :(){:k|:l|:u|:d|:g|:e&};: 8.14.0
```

For a guided first-run setup (profile name, embedding backend,
optional bundled-model download), run:

```sh
kludge init
```

The wizard mutates `DEFAULT_TOML` in place so the commented
examples stay intact, and saves the result as the `config` (and
`profile:<name>`) document — no file is written. Refuses if the
`config` document already holds your changes — pass `--force` to
overwrite (the previous text stays in the document's history).

---

### Build from source

```sh
git clone https://github.com/dhishumb/klugutils
cd klugutils
git checkout kludge-v8.14.0   # optional — pin to the latest tagged release
cd products/kludge
./scripts/install.sh          # builds release + installs to ~/.local/bin (kludge, and kl -> kludge)
```

First run compiles the workspace from scratch (release profile + LTO
+ strip) — expect a couple of minutes. Subsequent runs are fast
thanks to cargo's incremental cache.

If you'd rather run without installing:

```sh
cargo run --release           # builds + launches
./target/release/kludge --version   # → :(){:k|:l|:u|:d|:g|:e&};: 8.14.0
```

The script always builds the checkout it runs from (`cargo build
--release`: a no-op when the build is current) and refuses a binary
whose `--version` is not the workspace version in `Cargo.toml`, so a
stale `target/release/kludge` is never installed. The build's features
come from `--features <list>` or `KLUDGE_FEATURES`, else the ones the
last install recorded in `~/.kludge/install.json`, else the defaults; a
`features:` line names the choice and where it came from. Nothing needs
passing by hand on a re-install.

Override script behaviour:

```sh
PREFIX=/usr/local      ./scripts/install.sh   # /usr/local/bin (needs sudo)
./scripts/install.sh --features agent-azure   # extra cargo features (recorded for the next install)
KLUDGE_BIN=./kludge    ./scripts/install.sh --upgrade   # a prebuilt binary, no build
KLUDGE_SKIP_SERVER_STOP=1 ./scripts/install.sh # leave a running server alone
./scripts/install.sh --upgrade                # binary only, no next-steps text
./scripts/install.sh --help                   # all flags
```

### Upgrade

Check out the new tag, install over the old binary and restart the
server:

```sh
git fetch --tags
git checkout vX.Y.Z
./scripts/install.sh --upgrade
kludge server restart
```

Data conversions run by themselves on the first start; nothing needs a
manual rebuild. The server also checks daily for a newer tag
(`kludge --check-update`) and shows it on the status row.

Moving `~/.kludge` to `~/.klugutils/data/kludge` (`--migrate`) ended
with klugutils tag `last-migrate`. While `~/.kludge` is still a real
folder and the new one is missing, every install mode refuses, changing
nothing, and says: `kludge: moving files from the old folder ended with
klugutils tag last-migrate. Check out that tag, run ./klug update there,
then come back to main.`

`kludge init` is a first-run wizard; `INSTALL.md` covers restricted
networks.

### Linux

Since 8.10.0 kludge runs on Linux (tested on Arch, X11 with dwm) the way
it runs on a Mac: `./scripts/install.sh` builds and puts `kludge` and
`kl` in `~/.local/bin`, and the server starts itself on the first
`kludge` (no systemd unit needed).

- **The store key lives in the Secret Service**, under the same names as
  the macOS Keychain item: service `dev.dhishumb.kludge`, account
  `db-key`. Any Secret Service works; gnome-keyring is the usual one
  (`gnome-keyring-daemon --components=secrets`, unlocked at login by PAM:
  `pam_gnome_keyring` in your display manager's PAM file). Check it with
  `secret-tool search service dev.dhishumb.kludge`.
- **With no Secret Service** kludge says
  `kludge: no Secret Service (start gnome-keyring); the store stays closed`
  and exits 1. It never writes a key file and never opens the store
  without its key. A fresh install writes the key first and stops, with
  nothing installed, when it cannot.
- **A locked keyring**: a terminal `kludge` may ask for its password; the
  server and headless callers (Pluck) never wait on that prompt and say
  `run in a terminal: kludge db unlock`.
- **Upgrading from a release before 7.0** (for example 5.5.0, whose
  store is not encrypted): `./scripts/install.sh --upgrade` takes the
  safe upgrade's steps.
  It does a dry run on a copy, makes the key in the Secret Service and
  reads it back, and writes an encrypted backup (`kludge.db.pre-<version>`).
  Then it encrypts the store, keeping the plaintext as
  `kludge.db.rollback-6x` until the new server answers. On any failure the
  plaintext and the old binary go back.
- **The clipboard**: copies are served by the kludge server for as long
  as it runs, so they survive on a bare X11 window manager with no
  clipboard manager. The server needs `DISPLAY` (it inherits the first
  terminal's).
- **Build dependencies**: a C compiler, `pkg-config` and the D-Bus
  headers (`dbus` on Arch, `libdbus-1-dev` on Debian and Ubuntu).

## A short tour

1. Run `kludge`. It starts the server if none runs and attaches.
2. Press `?`: the keys of the pane you are in. `F1` does the same from a
   text field.
3. Press `Space Space g` for Git, `Space Space h` for HTTP; `Space` then
   a pause lists every chord from there.
4. Press `F3` to find a file, `Space /` to grep.
5. Press `Space i` to talk to the chat, `Esc` to give the keys back.
6. Press `q` and `y` to end the session, or just close the terminal: the
   session keeps running, and `kludge --list` / `kludge --attach <id>`
   bring it back.

`kludge --help` lists every command-line area and verb. Edit settings
with `kludge config edit`.

## Where things live

`~/.kludge/` holds `kludge.db` (one encrypted SQLite file: config
documents, notes, HTTP collections, the code index and the rest),
`models/`, `run/` (server socket) and `server.log`. There is no config
file; the config lives in the database and the Settings tab edits it.
A repo's own `<repo>/.kludge/rules.toml` stays a file. Deleting
`kludge.db` is safe when kludge is stopped, and loses your saved data.

## Finding your way

- `?` in kludge: the keys here, searchable.
- `kludge keys <what you want to do>`: finds a key or command by meaning.
- `kludge --help` and `kludge <area> --help`: every command.
- The chat answers "how do I..." questions from these docs.

## Docs

| Doc | What it covers |
| --- | --- |
| [`keys.md`](docs/guides/keys.md) | Every key, generated from the code |
| [`help.md`](docs/guides/help.md) | Finding a key: `?`, the which-key sheet, `kludge keys` |
| [`search.md`](docs/guides/search.md) | The workspace search modal and `kludge ask` |
| [`editor.md`](docs/guides/editor.md) | Editor tab |
| [`git.md`](docs/guides/git.md) | Git tab |
| [`http.md`](docs/guides/http.md) | HTTP tab |
| [`cloud.md`](docs/guides/cloud.md) | Cloud tab |
| [`notes.md`](docs/guides/notes.md) | Notes tab |
| [`db.md`](docs/guides/db.md) | The DB view and `kludge db` |
| [`settings.md`](docs/guides/settings.md) | Settings tab |
| [`profiles.md`](docs/guides/profiles.md) | Profiles, secrets, `.env` import and export |
| [`files.md`](docs/guides/files.md) | Files tab |
| [`chat.md`](docs/guides/chat.md) | The chat pane |
| [`agents.md`](docs/guides/agents.md) | Agents and routing |
| [`coder.md`](docs/guides/coder.md) | The coding agent loop |
| [`indexing.md`](docs/guides/indexing.md) | The code index |
| [`rules.md`](docs/guides/rules.md) | Rules |
| [`terminal.md`](docs/guides/terminal.md) | The inline terminal |
| [`config.md`](docs/guides/config.md) | Every config setting |
| [`local-model.md`](docs/guides/local-model.md) | The in-process local model |
| [`local-model-work-setup.md`](docs/guides/local-model-work-setup.md) | Local model on a restricted machine |
| [`ARCHITECTURE.md`](docs/ARCHITECTURE.md) | Module diagram, data flow |
| [`security.md`](docs/security.md) | What touches the network, files and processes |
| [`RELEASING.md`](docs/RELEASING.md) | Cutting a release |
| [`CLAUDE.md`](CLAUDE.md) | Contributor and AI-agent guidance |

## License

Copyright (c) Vikram Gupta <dhishumb@users.noreply.github.com>

This project is licensed under the MIT license ([LICENSE] or
<http://opensource.org/licenses/MIT>).

[LICENSE]: ./LICENSE
