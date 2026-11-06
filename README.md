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

A terminal UI workbench of slightly-hacked-together tools. Tabs across
the top hold independent utilities; a persistent chat agent at the bottom
can drive any tab.

The name is on purpose.

> Built with [Claude](https://claude.ai). Most of the implementation work
> — and a good chunk of these docs — was driven by Claude pair-programming
> sessions.

> **Testing this for me?** Read [Quick start](#quick-start) →
> [First 10 minutes](#first-10-minutes-guided-tour) → keep
> [Troubleshooting](#troubleshooting) and [Known limitations](#known-limitations--rough-edges)
> open in another window. If something breaks, see
> [Filing a useful bug report](#filing-a-useful-bug-report).

## Contents

- [What you get](#what-you-get)
- [Quick start](#quick-start)
  - [System prerequisites](#system-prerequisites)
  - [Install from a release](#install-from-a-release)
  - [Build from source](#build-from-source)
- [First 10 minutes (guided tour)](#first-10-minutes-guided-tour)
- [The layout](#the-layout)
- [Global keybindings](#global-keybindings)
- [Tab 1 — Editor](#tab-1--editor)
- [Tab 2 — Git](#tab-2--git)
- [Tab 3 — HTTP](#tab-3--http)
- [Tab 4 — Cloud](#tab-4--cloud)
- [Tab 5 — Notes](#tab-5--notes) (with the DB view)
- [Tab 6 — Settings](#tab-6--settings)
- [Tab 7 — Files](#tab-7--files)
- [The chat pane](#the-chat-pane)
- [Inline terminal](#inline-terminal)
- [System / process popup](#system--process-popup)
- [Configuration](#configuration)
- [Where things live on disk](#where-things-live-on-disk)
- [Troubleshooting](#troubleshooting)
- [Known limitations & rough edges](#known-limitations--rough-edges)
- [Tips & gotchas](#tips--gotchas)
- [FAQ](#faq)
- [Filing a useful bug report](#filing-a-useful-bug-report)
- [Going deeper](#going-deeper)

## What you get

A single binary with seven tabs (in the default order - `[ui] tabs`
reorders them):

- **Files tab** — three-pane explorer (parent / current / preview) with
  text/image/SVG preview, a modal in-place editor (LSP diagnostics
  included), and the usual yank/cut/paste/rename/delete.
- **HTTP tab** — Bruno-style request builder: method + URL bar with
  yank chord (`Y` full URL, `yh`/`yp`/`yq` for host/path/query),
  collections + envs in the sidebar, tabbed
  params / headers / body / auth / scripts pane, response pane
  underneath. Multi-slot via `}`/`{`. Curl import (`I`), a searchable
  request history (`'`), an editable cookie jar (`C`), Digest / NTLM /
  AWS SigV4 auth and client certificates, a runner with data files and
  JUnit reports (`kludge http run` for CI), Insomnia / HAR import,
  Postman / OpenAPI export, copy as code (`yC`).
- **Editor tab** — multi-buffer modal editor with arbitrary recursive
  splits, a file-explorer sidebar, named workspaces. LSP (completion,
  hover, go-to-def, code actions, signature help, diagnostics) and
  DAP step-debug (breakpoints, multi-thread, vscode-js-debug
  parent/child sessions); `F5` also lists a project's
  `.vscode/launch.json` configurations, Python venvs resolved.
- **Git tab** — lazygit-flavored repo browser: branches, status, log,
  open PRs, stashes and a diff preview. `Enter` on a file, commit, PR
  or stash opens a full-tab **review view** (file list with viewed
  marks, collapsible per-file diffs with both line numbers, word-level
  highlights, syntax colour, expandable context, hunk / line staging),
  unified or side by side (`t`; split needs a 120-column diff pane).
  Hunk-level staging (`s`/`u` in the preview),
  stash management (`T`), blame popup (`gb`), conflict resolution
  UI (`M` on a `U/U` file), interactive rebase (`I` in Log:
  `p`/`s`/`f`/`d` + `J`/`K` reorder + `x` execute, `Y`/`N` for
  continue/abort). Full `gh` PR flow incl. review threads + replies
  (`H` → `t` → `r`).
- **Notes tab** — vector-searchable markdown notes with YAML-lite
  front-matter (`title` / `tags` / `pinned` / `category`).
  Inline image attachments via `i` (file path prompt) — images
  render at the position the markdown declares using a custom
  `kludge://image/<id>` URL scheme. `[[wiki-link]]` cross-references
  with `f` to follow. Filter by tag (`t`) or category (`C`).
  Its second view (`L`) is the **DB browser** for the embedded
  store (chunks, meta, transcripts, workspaces, HTTP collections,
  notes, …) with row deletes, table drops and compaction, plus an
  inline vector-search UI over the indexed code.
- **Settings tab** — the config documents (`config`, `keymaps`,
  `debug`, `rules`, config overlays shown as `overlay:<name>`) as a
  property grid with types, folds, compact add forms, delete / yank /
  paste and a filter; a raw-TOML mode that validates with the real
  parser before it saves; history with restore. A save reloads every
  attached terminal. Also the **profiles** (`local` / `dev` / `qa` /
  `prod` / `sandbox` / yours): `KEY=value` sets in two parts - `[http]`
  for HTTP `{{KEY}}`, `[env]` exported to what the terminal spawns
  (inline terminal, `!sh`, debug launches, git) - with masked secrets,
  range edits, `.env` import / export and a raw `.env` mode; each
  terminal picks its own (`profile:<name>` in the tab bar).
- **Cloud tab** — browse Valkey (Redis-compatible), S3 and DynamoDB
  with the active profile's credentials, three panes per view
  (namespaces / buckets / tables, then keys / prefixes and objects /
  items, then the detail): a live `/` filter at every level, Valkey
  value search, paging with `G`, the HTTP response viewer for values
  (folds, search, JSON path filter; DynamoDB types unwrapped), and `s`
  to export objects, items (JSON lines / CSV) and keys. No AWS SDK
  (SigV4 and RESP are built in). Read-only unless `[cloud]
  allow_writes = true`, and every write confirms.
- **Chat pane** — always-on assistant at the bottom. Pluggable
  backends (ACP / ollama / claude / aider / copilot / echo /
  broadcast). Rules- or embeddings-based routing. `@`-picker
  attaches ad-hoc context. `!agent <utterance>` runs the full
  decompose → plan → step → apply → test → review loop, with
  multi-hop retrieval, resumable runs (`!resume`), AST-based
  Rust lints, and step-DAG analysis (`!plan-deps`).
- **Inline shell terminal** — backtick-toggle a real shell into the
  chat slot, so you don't have to leave the app.

## Quick start

Pick one path:

- **[Install from a release tarball](#install-from-a-release)** — no
  Rust toolchain needed. macOS Apple Silicon prebuilt today;
  Linux / x86_64 macOS users build from source for now.
- **[Build from source](#build-from-source)** — clone + cargo. Works
  on every platform Rust runs on.

Before either path, set up the system tools kludge expects.

### System prerequisites

#### Required

| Tool                  | Purpose                                                   | Install                                          |
| --------------------- | --------------------------------------------------------- | ------------------------------------------------ |
| A modern terminal     | Truecolor; image preview needs kitty-graphics or sixel    | iTerm2, WezTerm, Kitty, Ghostty, Alacritty, …     |
| `git`                 | Git tab + `find_repo_root` for the coder loop             | `brew install git` · `apt install git`           |
| `bash`                | `./scripts/install.sh`                                    | (preinstalled on macOS / Linux)                  |

macOS / Linux are tested. Windows hasn't been; expect rough edges.

#### Required only if you're building from source

| Tool                  | Purpose                                                   | Install                                          |
| --------------------- | --------------------------------------------------------- | ------------------------------------------------ |
| **Rust toolchain**    | `cargo build --release`. Edition 2024 → stable 1.85+      | `curl --proto =https --tlsv1.2 -sSf https://sh.rustup.rs \| sh` |

After the rustup install, restart your shell or `source $HOME/.cargo/env`,
then verify with `rustc --version` (should print `rustc 1.85.x` or later).

#### Strongly recommended (RAG + agents)

| Tool                                  | Purpose                                                  | Install                                          |
| ------------------------------------- | -------------------------------------------------------- | ------------------------------------------------ |
| **`ollama`**                          | Local LLM runtime — backs the chat pane's "help" role and embeds the coder index | <https://ollama.com/download> · `brew install ollama` |
| **`ollama pull nomic-embed-text`**    | Default embedding model for `!index` RAG                 | `ollama pull nomic-embed-text` (~270 MB)         |
| **`ollama pull llama3.1:8b`**         | Default local chat / help-role model                     | `ollama pull llama3.1:8b` (~4.7 GB)              |

Start the ollama server before launching kludge:

```sh
ollama serve &       # background process; one-time per session
```

#### Optional helpers (auto-detected on `$PATH`)

| Tool                                  | What it unlocks                                          | Install                                          |
| ------------------------------------- | -------------------------------------------------------- | ------------------------------------------------ |
| `gh` (auth'd via `gh auth login`)     | Git tab PR popup (`H` key) — list / view / approve / comment / threads | `brew install gh` · `apt install gh`             |
| `fzf`                                 | Files-tab fuzzy navigation (`f` / `/`)                   | `brew install fzf` · `apt install fzf`           |
| `fd` / `rg` (ripgrep)                 | Faster file walks + `!grep` + Editor `:grep` (in-process fallback works without it) | `brew install fd ripgrep` · `apt install fd-find ripgrep` |
| `rust-analyzer`                       | Editor LSP for Rust                                      | `rustup component add rust-analyzer`             |
| `gopls`                               | Editor LSP for Go                                        | `go install golang.org/x/tools/gopls@latest`     |
| `pyright-langserver`                  | Editor LSP for Python                                    | `npm i -g pyright`                               |
| `typescript-language-server`          | Editor LSP for TS / JS                                   | `npm i -g typescript-language-server typescript` |
| `lldb-dap` / `codelldb`               | Editor DAP for Rust / C / C++                            | macOS: `xcode-select --install`; codelldb via the VS Code extension or release tarball |
| `delve` (`dlv`)                       | Editor DAP for Go                                        | `go install github.com/go-delve/delve/cmd/dlv@latest` |
| `debugpy`                             | Editor DAP for Python                                    | `pipx install debugpy` (or per-venv)             |

Missing tools degrade gracefully — no LSP, no fuzzy search, no PR
popup, etc. — instead of erroring. So you can ship with just the
required tools and add the optional ones when you reach for the
features that need them.

#### Recommended chat agents

Configured in the `config` document (`kludge config edit`) after
install. See [`docs/guides/agents.md`](docs/guides/agents.md) for full
templates.

| Agent kind   | When to use                                                          | Cost / model notes                              |
| ------------ | -------------------------------------------------------------------- | ----------------------------------------------- |
| **ollama**   | Local, free, fast. Help-role (RAG-aware kludge usage answers) and a sane fallback. | `llama3.1:8b` is the kludge default; `mistral:7b` or `qwen2.5:7b` also fine. |
| **claude**   | Best-in-class code generation. Quality-first home setup.             | Anthropic API key or the local `claude` CLI binary; configure via `kind = "acp"`. |
| **copilot**  | Cost-sensitive work setup (free / low-multiplier models).            | GitHub Copilot CLI (`gh copilot`) or the ACP shim. |
| **aider**    | Focused single-file edits.                                           | `pipx install aider-chat`.                       |
| **echo**     | Smoke testing the chat plumbing.                                     | Built-in; no external dep.                       |

A sensible cost-conscious profile for everyday work:

```toml
# Local fallback that answers "how do I do X in kludge" questions.
[[agents]]
name        = "ollama"
kind        = "ollama"
endpoint    = "http://localhost:11434"
model       = "llama3.1:8b"
roles       = ["chat", "help", "explain", "commit", "pr_comment", "fallback"]

# Optional — point the coder roles at whichever agent you want
# driving the !agent loop. Falls back to the chat default if unset.
[coder.roles]
planner  = "ollama"     # planning is cheap
coder    = "ollama"     # swap to "claude" / "copilot" at home
reviewer = "ollama"
```

A quality-first home profile:

```toml
[[agents]]
name = "ollama"; kind = "ollama"; endpoint = "http://localhost:11434"
model = "llama3.1:8b"; roles = ["chat", "help"]

[[agents]]
name = "claude"; kind = "acp"
command = "claude"      # or whatever your local Claude CLI is
roles   = ["coder"]

[coder.roles]
planner  = "ollama"
coder    = "claude"
reviewer = "ollama"
```

---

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
# → kludge 2.0.1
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
git clone https://github.com/dhishumb/kludge
cd kludge
git checkout v7.1.0        # optional — pin to the latest tagged release
./scripts/install.sh          # builds release + installs to ~/.local/bin (kludge, and kl -> kludge)
```

First run compiles the workspace from scratch (release profile + LTO
+ strip) — expect a couple of minutes. Subsequent runs are fast
thanks to cargo's incremental cache.

If you'd rather run without installing:

```sh
cargo run --release           # builds + launches
./target/release/kludge --version   # → kludge 3.18.0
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

#### What `~/.kludge/` looks like after install

The installer seeds nothing. The first server start creates:

```
~/.kludge/
├── kludge.db               the store (one SQLite file): the config documents + everything else
├── models/                 bundled embedding model (`kludge fetch-models`)
├── run/                    server socket + pid (or $XDG_RUNTIME_DIR/kludge)
├── server.log              daemon stdout/stderr
├── imported/               pre-v3.8 *.toml files, moved here after their one-time import
└── dap.log                 DAP + panic log (auto-created)
```

There is no config file. The config documents — `config`, `keymaps`,
`debug`, `rules` and `profile:<name>` — are rows in `kludge.db`, each
keeping its last 20 versions; edit them in the Settings tab (tab 6, or
`kludge config edit [doc]`, which opens it when a server runs and
`$EDITOR` otherwise), or `kludge config export [doc]` / `kludge config
import <doc> <file>`, and `kludge config list` shows what's stored. A repo's own
`<repo>/.kludge/rules.toml` stays a file. `kludge.db` is the
entire embedded database (config, HTTP collections, notes, coder
index, transcripts, breakpoints, run records, …).

#### First-launch checklist

```sh
# 1. Ollama up + models pulled.
ollama serve &
ollama pull nomic-embed-text
ollama pull llama3.1:8b

# 2. (Optional) gh auth so the Git tab's PR popup works.
gh auth login

# 3. Launch.
kludge

# 4. Inside kludge — focus chat (i), then:
!reload          # picks up any config edits
!index           # walks the current repo, embeds chunks, captures a directory map
!tree            # eyeball the captured map

# 5. First coder run — pick a small task.
!agent add a doc comment to the top of src/main.rs
```

Run `kludge config edit` to wire your real agents (the bundled
default points at the local ollama). See
[`docs/guides/agents.md`](docs/guides/agents.md) for a tour of options
or copy a snippet from the "Recommended chat agents" table above.

## First 10 minutes (guided tour)

Run this top-to-bottom; it exercises the most-used paths in every tab.

### 0. Sanity check

```sh
cargo run --release
```

You should land on the **Editor** tab (empty: no buffer is open yet);
the **Files** tab is `7`, in the directory you launched from.
Bottom of the screen has the chat pane. If the screen is blank, your
terminal might be too narrow — kludge needs ~100 cols to be usable.

Press **`?`**. The help overlay should pop up. `j`/`k` and `h`/`l`
move around it, `/` searches, `q` dismisses it.

### 1. Files tab — browse, preview, search

1. Press `7` for the Files tab. Use `j` / `k` to move the cursor in the middle pane.
2. `l` (or `→`) to enter a directory. `h` (or `←`) to go up. The right
   pane previews whatever the cursor is on.
3. Press `.` — hidden files toggle on/off.
4. Press `/`. The fuzzy-finder opens and grep matches stream in. Pick
   one with `Enter`. The Files tab `cd`s to that file's parent and
   selects it.
5. Press `f` and type: the listing narrows as you type (`Enter` keeps
   the filter, `Esc` clears it). `s` cycles the sort, `S` reverses it.
6. Move the cursor onto a small text file, press `l`. The right pane
   becomes a modal editor. Type `:q` to back out (or actually edit
   it, `:w` to save).
7. Press `Y` on any file. The full path is now on your system clipboard.

### 2. Editor tab — splits & buffers

1. Press `1` (or `Tab` until you reach Editor).
2. `:e src/main.rs` (or any path) to open a buffer.
3. `:vsp src/app.rs` to split vertically. `:sp` for horizontal.
4. `<space> h` / `<space> l` to bounce between panes (`<space>` is
   the default leader).
5. `<space> z` maximizes the current pane; press it again to restore.
6. `:bn` / `:bp` (or `Tab` / `S-Tab` while in normal mode) cycles
   buffers in the active pane.
7. `<space> e` toggles the explorer sidebar. `j` / `k` to move,
   `Enter` to open a file into the active pane.
8. `:wsave demo` to save this layout. `:enew`, `<space> z`, mess
   things up. `:wload demo` puts it back.

If you have a language server on `$PATH`, opening a matching file
should yield diagnostics within a few seconds — red/yellow underlines,
plus `E:N W:N` counts in the status line.

### 3. Git tab — status, diff, commit

You need a configured git repo. The simplest config:

```toml
# kludge config edit
[git]
repos = ["~/source"]   # or wherever you keep code
```

Then:

1. Press `2`.
2. `r` opens the repo dropdown — pick one. (Auto-rescan happens once
   per launch; press `r` again to refresh.)
3. `S` to focus the Status pane. Stage with `s`, unstage with `u`,
   discard with `d` (`y/N` confirm).
4. `c` to commit — kludge writes `.git/COMMIT_EDITMSG` with a status
   template, suspends to `$EDITOR`, then runs `git commit -F` on save.
5. `L` for the log pane, `Enter` to `git show` the selected commit
   into the diff pane. Modal motions work in the diff.
6. `B` for branches, `Enter` to check one out (`y/N` if dirty).

### 4. Chat — ask, attach, run a plan

1. Press **`i`** to focus the chat input (any tab).
2. Type `!help` and press Enter. The full command list appears.
3. Type `!agents` — should show the bundled `echo` agent at minimum.
4. Type a question. Without a real agent configured, you'll get the
   echo response (it just bounces your text back). That's expected.
5. Press `Esc` to leave the input.
6. While unfocused, press `\`. Chat collapses → normal → maximized.

To wire up a real agent, run `kludge config edit` (the default
document already has commented-out stubs), then `!reload` in chat. See
[`docs/guides/chat.md`](docs/guides/chat.md).

### 5. Inline terminal & process popup

1. From any tab, press **`` ` ``** (backtick). A real shell opens in the
   chat slot. Run any command; backtick again to hide it. Backtick a
   third time to maximize. State is preserved across cycles.
2. Press **`~`**. The process popup opens — CPU & memory sparklines
   plus a process list. `/` to filter by name, `K` to SIGTERM (`y/N`
   confirm). `~` or `Esc` closes it.

### 6. Suspend without quitting

Press `!`. kludge suspends to `$SHELL`. Type `exit` to come back exactly
where you left off. (No `Ctrl-Z` job-control nonsense — the binary is
just paused.)

If everything above worked, the build is healthy. If something didn't,
jump to [Troubleshooting](#troubleshooting).

## The layout

```
+---------------------------------------------------+
| [1 Editor] [2 Git] [3 HTTP] ...  profile:local   |  tab bar
+---------------------------------------------------+
|                                                   |
|             active tab body                       |
|                                                   |
+---------------------------------------------------+
| > chat input                                      |  chat agent
| assistant: ...                                    |  (collapsible)
+---------------------------------------------------+
```

The tab bar's `profile:<name>` is this terminal's active profile (see
[Tab 6 — Settings](#tab-6--settings)): what `{{KEY}}` resolves from in
the HTTP tab, and the environment (its `[env]` part) of what this
terminal spawns. Each terminal has its own. Switch it from any tab with
`<leader> p` — the **profile picker** (`@` marks the current one,
`Enter` sets it, `Esc` cancels) — or the palette's "Set app profile...";
in the HTTP tab the palette also has "Set HTTP profile...", which pins a
profile for `{{KEY}}` there only. Profile names are case-insensitive
(`QA` is `qa`), and every profile carries the cloud keys (`AWS_REGION`,
`CLOUD_USER`, `CLOUD_PASSWORD`, `CLOUD_ROLE`, `CLOUD_ACCOUNT`,
`CLOUD_LOGIN_CMD`, `VALKEY_URL`) in its `[env]` part, empty until you
fill them - an empty one is unset, never exported as "".

Press `?` at any time for the keybinding modal — it always knows the
current bindings, including any chord/widget context. From a tab that
captures input (an editor buffer, an HTTP field, the notes editor) a
bare `?` is text, so use `F1` or `<leader> ?` instead — both
open the same modal. It opens on **Here**: the keys of the pane (or
popup, or editor mode) you were in, with a full description each —
`Here: Profiles list`, `Here: insert mode`, `Here:
Status pane` — so "which key, from here?" is the first thing you see.
Below it are the tab's most-used keys and every other category, in
browse mode: `j`/`k` move, `h`/`l` (or `Tab`) switch category, `q`
closes. Press `/` for the search prompt on the bottom line: every
binding in every category is fuzzy-ranked with the matched characters
highlighted, and when an embedding backend is reachable, bindings that
fuzzy missed but mean the same thing are appended as `~related`.
`Enter` keeps the hits up so you can `j`/`k` through them; `Esc` clears
the query. There is no hint bar — the row belongs to the tab; the Here
section is where a pane's keys live.
Instead, pausing with a chord prefix pending (`<leader>`, or one of the
editor's `<leader> w` / `D` / `t` groups, or its `z` fold / scroll
chord) opens a **which-key sheet**
over the bottom of the tab listing every key that means something from
there; it follows you deeper, closes when the chord resolves, and costs
nothing until you pause. Tune the delay with `[editor]
which_key_delay_ms` (300 ms; `0` opens it at once).

## Global keybindings

These work from any tab when no widget is capturing input.

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `?`            | Searchable keybinding modal (categories · fuzzy · semantic) |
| `F1`           | Same modal, from anywhere — including inside an editor buffer |
| `<leader> ?`   | Same modal — the chord the editor answers too |
| `q`            | Quit                                                |
| `Tab` / `S-Tab`| Cycle tabs                                          |
| `1`–`9`        | Jump to tab N                                       |
| `<leader> 1`–`9` | Jump to tab N — the editor answers it from inside a buffer too |
| `F3` / `<leader> f` | Workspace search, Files mode (`F3` works from anywhere) |
| `<leader> /`   | Workspace search, Text mode                         |
| `F4`           | Open the cross-app command palette (works from anywhere) |
| `i`            | Focus chat input                                    |
| `Esc`          | Leave chat / modal / focused widget                 |
| `\`            | Cycle chat pane: collapsed → normal → maximized     |
| `` ` ``        | Cycle inline shell terminal (state preserved)       |
| `!`            | Suspend kludge to `$SHELL`; exit shell to return    |
| `~`            | Toggle the system / process popup                   |

There are intentionally **no `Ctrl-*` or `Alt-*` shortcuts** — Ctrl
combos collide with a terminal multiplexer's keymap and Alt combos with
tiling window managers (AeroSpace). Global keys are F-keys or
`<leader>` chords; the debugger owns `F5` and `F8`–`F11`. To leave a
tab that is capturing input, press `Esc` first.

### Workspace search

`F3` / `<leader> f` (Files) and `<leader> /` (Text) open one modal that
searches the workspace four ways — **Files** (fuzzy path), **Text**
(grep: `rg` if installed, else in-process), **Semantic** (vector search
over the coder index) and **Ask** (a one-shot answer citing indexed
sources); `Tab` / `S-Tab` switch mode and keep the query.

| Key | Action |
| --- | --- |
| type / `Backspace` | Edit the query |
| `Tab` / `S-Tab` | Cycle Files / Text / Semantic / Ask |
| `Up` / `Down`, `PgUp` / `PgDn` | Move the selection; `S-Up` / `S-Down` scroll the preview |
| `Enter` | Open in the Editor at the line (Ask: send the question first) |
| `F6` | Search another folder: a path, `~/...`, or relative to the current root (`..` works); `Up` / `Down` recall this session's last 8 roots |
| `F7` | Filter form: types, include globs, exclude globs, path prefix — kept for the session |
| `i` | When Semantic / Ask says `no index for <root> (press i to index it)`: index it, with `indexing N/M files` in the footer, then re-run |
| `F2` | (Ask) send the finished answer to chat as context |
| `Esc` | Close |

Filter tokens in the query narrow every mode and show as chips in the
header: `t:py` / `t:rs` (file types — rg's names), `g:services/billing/**`
(include glob, repeatable), `!g:*_test.py` (exclude glob), `in:src/`
(path prefix). A token overrides the same field of the `F7` form for
that query. A glob with a `/` matches the path from the root, one
without matches the file name.

`[search] exclude = ["target/", "*.lock", "node_modules/"]` and a
per-repo `.kludge/search-ignore` (both gitignore syntax) keep paths out
of Files, Text and `!index`. When Semantic or Ask comes back empty the
modal says why: no index for the root, the model loading, or
`embeddings unavailable: <reason>` (missing bundled model files name
`kludge fetch-models`). `:grep --root <dir> <pattern>` opens Text mode
over another folder from the editor.

### Command palette

`F4` opens a fuzzy palette listing every app action (help,
focus chat, cycle terminal, quit, …), every tab (jump to N),
and every chat slash-command (`!index`, `!agent`, `!ship`, …).
Type to filter (case-insensitive substring; matches on the
visible label rank ahead of matches in the hint text). Picking
an App entry runs it. Picking a Tab jumps to it. Picking a Chat
entry pre-fills `!<cmd> ` into the chat input and focuses chat
so you can complete arguments before pressing Enter.

The palette is built fresh each time it opens, so addon tabs
disabled via cargo features auto-drop and don't appear in the
list.

The **End this session** entry (keymap action `session.end`) asks
once more before it acts — `Enter` / `y` ends the session for good,
`Esc` / `n` goes back to the list.

### Client / server sessions

`kludge` runs Emacs-style: a background server owns the state and
each terminal attaches as a thin client. A session outlives the
terminal it was started from, so a closed or crashed terminal leaves
it running, detached, until you reattach or end it.

| Command                  | Does                                                    |
| ------------------------ | ------------------------------------------------------- |
| `kludge`                 | Attach a new session (auto-starts the server)           |
| `kludge --list`          | List sessions: state, open buffers, age, tab, directory |
| `kludge --attach <id>`   | Re-attach to a detached session                         |
| `kludge --end <id>`      | End a session for good (not just detach)                |
| `kludge --end-detached`  | End every session with no terminal attached             |
| `kludge --standalone`    | Single process, no server (escape hatch)                |
| `kludge --check-update`  | Ask the install checkout's remote for a newer release now |
| `kludge server status`   | Sessions, embedding-model residency, server threads     |
| `kludge server start\|stop\|restart` | Manage the daemon                          |
| `kludge debug vscode [dir]` | Print a project's `.vscode/launch.json` as `[[launch]]` TOML to paste into the `debug` document |

From inside kludge, `<leader> <leader> <leader>` (or F4 > "Switch
session...") lists the server's sessions: `Enter` moves this terminal to
a detached one - the session you leave keeps running, detached - `n`
starts a new one in this directory, `d` ends a detached one.

Once a day the server asks the checkout you installed from
(`scripts/install.sh` records it in `~/.kludge/install.json`) for its
tags; a newer `vX.Y.Z` puts the upgrade command on the status row until
you dismiss it (F4 > "Dismiss update notice"). `[ui] update_check =
false` turns it off.

With `[router.embeddings] backend = "bundled"` the ONNX model is not
loaded when the server starts; the first semantic query loads it and
it is dropped again after `idle_unload_minutes` (5) unused.

### Session restore

Kludge persists the active tab, chat viewport position, and the
editor's last project root to a small JSON blob at KV table
`session/v1`. On next launch they're restored so you come back
where you left off — no cold-start. The editor's existing
auto-workspace machinery carries the actual buffer set + split
layout + cursors; the session blob just remembers which project
to re-enter. Missing files are silently skipped on restore.

## Tab 1 — Editor

The canonical place to actually edit files. Multi-buffer, arbitrary
recursive splits, modal editing (normal / insert / visual), LSP
diagnostics, line-number gutter, and a file-tree sidebar. Inherits the
host terminal palette — no painted background — so it blends with
whatever theme you're running.

Open files via `E` on a file in the Files tab, `:e <path>` from any
buffer, or the explorer sidebar.

| Key                                  | Action                                  |
| ------------------------------------ | --------------------------------------- |
| modal motions                        | `h j k l w b e W B E ^ 0 $ gg G H M L` + counts — see [Vim motions](#vim-motions) |
| `i` / `a` / `o`                      | Enter insert mode                       |
| `za` / `zo` / `zc` / `zR` / `zM`     | Toggle / open / close / open all / close all folds — see [Folding](#folding) |
| `Esc`                                | Back to normal mode                     |
| `:e <path>` / `:enew`                | Open / create scratch buffer            |
| `:w` / `:q` / `:wq` / `:x`           | Save / close / save+close active buffer |
| `Tab` / `S-Tab`                      | Cycle active pane through buffer list   |
| `:b <n>` / `:b <name>`               | Switch to buffer N / by partial path    |
| `:bn` / `:bp`                        | Next / previous buffer                  |
| `:bd[!]` / `:bdl` / `:bdr` / `:bdo`  | Close buffer / left / right / others    |
| `:close[!]`                          | Close active pane (buffer stays in list)|
| `:sp` / `:vsp` / `:only`             | Horiz / vert split / collapse to one    |
| `<leader> h/j/k/l`                   | Geometric pane focus (leader = `space`) |
| `<leader> n` / `<leader> p`          | Cycle through panes                     |
| `<leader> z`                         | Toggle maximize the active pane         |
| `<leader> 1..9`                      | Jump to top-level kludge tab N (state preserved) |
| `Shift + ←/→/↑/↓`                    | Resize the nearest matching divider     |
| `<leader> e`                         | Toggle the explorer sidebar             |
| `Y` / `p` / `P`                      | Yank the line / put after / put before — the register is the system clipboard |
| `:set nu` / `:set rnu` / `:set nonu` | Line numbers: absolute / relative / off |
| `:wsave <name>` / `:wload <name>`    | Save / load a named workspace           |
| `<leader> w n` / `<leader> w p`      | Cycle workspaces                        |
| `:grep [--root <dir>] <pattern>`     | Workspace search modal, Text mode, pre-filled (over `<dir>` when given) |
| `K` (normal mode)                    | LSP hover at the cursor                 |
| `<leader> r d` (normal mode)         | LSP go-to-definition (opens / focuses target file, seeks cursor) |
| `<leader> a` (normal mode)           | LSP code actions popup                  |
| `Up` / `Down` (popup open)           | Move selection in completion / code-actions popup |
| `Enter` (popup open)                 | Accept the selected item                |
| `Esc` (popup open)                   | Dismiss the popup                       |
| `(` and `,` (insert mode)            | Auto-trigger LSP signature help         |
| `:help`                              | Pop the `?` overlay (`?` is search-back in normal mode) |

### Folding

`za` toggles the fold at the cursor, `zo` / `zc` open / close it,
`zR` / `zM` open / close every fold, `zj` / `zk` hop to the next /
previous fold header (`zJ` / `zK`: closed folds only), `zv` opens the
fold under the cursor, and `]z` / `[z` go to the end / start of the
fold you're in. With everything folded (`zM`), `zj` visits one fold per
keystroke. A closed fold shows as its first
line plus a dim `... N lines`, and a `+` (closed) or `-` (open) marker
sits left of the line numbers (`[editor] fold_gutter = false` hides the
markers).

Folds come from the language server when it offers them
(`textDocument/foldingRange` — rust-analyzer, pyright, gopls and
typescript-language-server do), otherwise from indentation, and from
headings in Markdown. The modeline says which: `fold:lsp`,
`fold:indent` or `fold:md`.

`j` / `k` step over a closed fold as one line. Searching (`/`, `n`,
`*`), `:N`, go-to-definition, a workspace-search hit or a debugger stop
that lands inside a fold opens it, and so does any edit that touches
one — typing on its first line, `dd`, a paste, or another terminal
changing that text. Which folds are closed is per terminal, like the
cursor: two terminals on one file fold independently.

### Vim motions

Everything is a bare key or a sequence of bare keys — no `Ctrl`, no
`Alt`. These work in every vim-style text box (Editor, Files inline
edit, Git commit / PR, Notes); folding is Editor-only.

| Group        | Keys |
| ------------ | ---- |
| Counts       | `{n}` before a motion or operator: `5j` `3w` `2dd` `4x` `3>>`; `{n}G` / `{n}gg` go to line n. A counted command undoes with one `u`. |
| Find in line | `f` `t` `F` `T` + a character, `;` / `,` to repeat / reverse; also after an operator (`dt)`, `cf,`) |
| WORD / end   | `W` `B` `E` (whitespace-separated words), `ge` (end of the previous word), `^` |
| Screen       | `H` `M` `L` (top / middle / bottom line); `zz` `zt` `zb` scroll the cursor line to centre / top / bottom |
| Operators    | `d` / `c` / `y` + any motion: `dw` `de` `db` `d$` `d0` `dG` `dgg` `dj` `dk` `dt)`; `dd` `cc` `yy`; `C` = `c$`, `s` = `cl`, `S` = `cc`, `Y` = `yy`, `D` = `d$` |
| Text objects | `i` / `a` + `w` `W` `"` `'` `` ` `` `(` `)` `b` `{` `}` `B` `[` `]` `<` `>` after `d` / `c` / `y` or in visual mode: `diw` `ci"` `da(` `yi{` |
| Repeat       | `.` repeats the last change, inserted text and count included; `3.` sets a new count |
| Search word  | `*` / `#` search the whole word under the cursor forward / backward; `n` / `N` continue |
| Indent       | `>>` / `<<` (with a count), `>j`, visual `>` / `<` — one `tab_width` of spaces, or a tab in a tab-indented file |
| Small edits  | `r{c}` replace a character, `~` toggle case, `P` put before, `J` / `gJ` join with / without a space |
| Redo         | `U` — no Ctrl needed (`Ctrl+R` still works where the terminal passes it) |

For vim's Ctrl-only keys: `U` is redo, and `PgUp` / `PgDn` (or `zz`)
stand in for `Ctrl+U` / `Ctrl+D`.

Workspaces bundle the open buffers + split layout + explorer state +
line-number mode under a name, persisted across restarts. `:wlist`
shows them, `:wdel <name>` removes one. `:wload` refuses if any
current buffer is dirty — save (`:w`) or discard (`:bd!`) first.

Each pane has a status line at the bottom with mode badge, relative
path, dirty marker, cursor position, current git branch, and LSP
error/warning counts.

LSP servers spawn lazily per `(language_id, workspace_root)` and are
reused across files. Diagnostics show as red/yellow underlines plus
counts in the status line. If the language-server binary isn't on
`$PATH`, the editor still works as a plain modal editor — no
diagnostics, but no error either.

**Completion** triggers automatically as you type identifier-like
characters in insert mode (alphanumerics, `_`, `.`, `:`). A popup
appears under the cursor; `Up` / `Down` (or `Tab` / `Shift-Tab`) move
the selection, `Enter` accepts, `Esc` dismisses. When the server
provides a text edit (most do, including rust-analyzer), the existing
prefix is replaced cleanly.

**Hover** is `K` in normal mode (the standard vim convention). The
response renders just above the cursor with a soft cyan border. Any
keystroke dismisses it.

**Go-to-definition** is `<leader> r d` in normal mode. The target file
opens in the active pane (or the existing buffer is focused if it's
already open) and the cursor seeks to the symbol. Cross-file jumps
work the same way.

**Code actions** is `<leader> a` in normal mode. A popup lists the
available actions at the cursor; `Up`/`Down` navigate, `Enter`
applies. v1 applies actions whose edit targets the current buffer;
cross-file edits are reported as "open them and re-run" so nothing
gets silently rewritten on disk.

**Signature help** auto-triggers in insert mode when you type `(` or
`,`. A small popup above the cursor shows the function signature with
the active parameter underlined. Dismissed by `)`, `Esc`, or leaving
insert mode.

LSP positions are converted between char indices (edtui) and UTF-16
code units (LSP) on every boundary, so source with non-BMP characters
(emoji, some CJK) gets the right positions back from servers.

### Things to test

- [ ] Open the same file in two splits, edit one, see the other update
      (they share the buffer).
- [ ] `:wsave foo`, quit kludge, relaunch, `:wload foo` — layout
      restored.
- [ ] Open a deliberately-broken `.rs` file; LSP underlines should
      arrive within a few seconds.
- [ ] In insert mode, start typing an identifier (e.g. `Vec::n`). The
      completion popup should appear; `Down`/`Enter` to accept.
- [ ] In normal mode, place the cursor on a function/type name and
      press `K`. A hover popup with type info / docs appears.
- [ ] `<space> 1` from inside the editor — flips to Files tab, Editor
      state preserved when you come back.
- [ ] Open a `.rs` file, `zM` — every function collapses to one line
      with `... N lines`; `j` walks header to header; `/` for a word
      inside one opens it.
- [ ] `ciwfoo<Esc>`, then `w.` — the next word becomes `foo`; `u` twice
      undoes both.

## Tab 2 — Git

lazygit-flavored repo browser. Header shows the active repo and
current branch; lazygit's shape below it: a left column stacking
**Status / Branches / Log / Stashes / PRs** (each sized to its content,
Log taking the rest) and the **Preview** as the full-height main pane
on the right. From 180 columns the panes split into two columns —
Branches / Log, then Status / Stashes / PRs — beside the Preview. The
Status title carries `staged N | unstaged M | untracked K` and, with an
upstream, `ahead A behind B`. The PR pane lists open PRs with their
check status (`gh pr list`, refreshed at most once a minute or on `R`;
without `gh` it says so in one line). The Preview shows the first
screenful of the diff under the Status / Log cursor.

| Key                  | Action                                  |
| -------------------- | --------------------------------------- |
| `r` / `R`            | Open repo dropdown / refresh            |
| `B` / `S` / `L` / `D`| Focus Branches / Status / Log / Preview |
| `O` / `Z`            | Focus PRs / Stashes                     |
| `j` / `k`            | Move cursor in the focused pane         |
| `Enter` (Status / Log / PRs / Stashes) | Open the **review view** on that file / commit / PR / stash |
| `t` (review view)    | Unified / side by side; `h` / `l` scroll the halves in split (falls back to unified under a 120-column diff pane) |
| `Enter` (Branches)   | Check out the selected branch (`y/N` if dirty) |
| `s` / `u` / `d`      | Stage / unstage / discard (Status pane) |
| `s` / `u` (in Preview) | **Hunk-level** stage / unstage of the current diff hunk (uses `git apply --cached`) |
| `]` / `[` (in Preview) | Next / previous hunk                  |
| `za` / `zM` / `zR`   | Toggle fold under cursor / fold all / unfold all |
| `gb` (in Preview)    | **Blame** popup for the file under the cursor (`git blame --date=short`) |
| `A` / `U`            | Stage all / unstage all                 |
| `c`                  | Commit — inline kludge-editor on `.git/COMMIT_EDITMSG`; `:wq` runs `git commit -F`, `:q!` aborts |
| `T`                  | **Stash** popup (list / new / apply / pop / drop) |
| `M` (Status)         | **Resolve conflict**: parse `<<<<<<<` / `=======` / `>>>>>>>` blocks, side-by-side ours/theirs, `o`/`t`/`b` per hunk, `w` writes + `git add` |
| `I` (Log)            | **Interactive rebase** planner — cursor commit becomes base; `p`/`s`/`f`/`d` set action, `J`/`K` reorder, `x` executes |
| `Y` / `N` (any)      | `git rebase --continue` / `--abort` for a paused rebase |
| `P` / `p`            | Push / pull (`--ff-only`)               |
| `H`                  | Open the PR popup (requires `gh`)       |

Configure repos with `kludge config edit`:

```toml
[git]
repos = [
  "~/source/rust",          # parent dir — scanned up to 4 levels deep
  "~/source/rust/myutils",  # repo itself — included directly
]
```

Each path is **either** a repo (if it has a `.git/HEAD` of its own —
matching `.git/` directories without `HEAD`, or empty `.git/`
folders from aborted inits, are skipped) **or** a container scanned
up to 4 levels deep for repo markers. `node_modules`, `target`,
`build`, and hidden dirs are skipped. A repo must also have at
least one commit (`packed-refs` or any file under `refs/`) — fresh
`uv init` / `git init` scaffolds that never committed anything are
filtered out.

When the list is empty (or no real repos are found under any
configured path), the tab renders an explicit error pointing back at
the config. Edit the file and press `r` to rescan without restarting.

### Status indicator

The Status pane uses a two-glyph `XY` column — left is the **index**
(staged) state, right is the **working tree** (unstaged) state. Reading
the title bar tells you exactly what `git commit` would pick up:

```
 Status  staged 2 | unstaged 4
 ▌  M.  staged       src/main.rs        ← left M = green = staged
    .M  unstaged     src/lib.rs         ← right M = yellow = unstaged
    MM  staged+mod   src/app.rs         ← partial: staged AND new edits
    ..  ??           untracked          examples/agents/foo.toml
```

Hit `A` to stage everything in one shot (`git add -A`); `U` to unstage
everything (`git restore --staged .`).

### Pull requests (`H`)

`H` opens a modal PR list backed by the `gh` CLI (you need `gh` on
`$PATH` and authed via `gh auth login`).

| Key (in the PR popup)  | Action                                        |
| ---------------------- | --------------------------------------------- |
| `j` / `k` (in list)    | Select PR                                     |
| `Enter` / `l`          | View detail (body + comments)                 |
| `n`                    | Create a PR — inline kludge-editor with `# Base:` / `# Head:` lines that retarget the PR if edited |
| `R`                    | Re-run `gh pr list`                           |
| `a` (in detail)        | Approve — inline kludge-editor for the body, then `gh pr review --approve --body-file` |
| `c` (in detail)        | Comment — inline kludge-editor, then `gh pr comment --body-file` |
| `t` (in detail)        | **Threads** — fetch review comments via `gh api .../pulls/<n>/comments`; left list shows `path:position`, right pane shows the chain |
| `r` (in threads)       | Reply to the selected thread — inline kludge-editor; posts via `gh api -X POST .../replies` |
| `D` (in detail)        | Load the PR's full diff into the main Diff pane (folds + scrolls inherit from the diff view) |
| `o` (in detail)        | Open in browser (`gh pr view --web`)          |
| `h` / `Backspace`      | Back (detail → list, threads → detail)        |
| `q` / `Esc`            | Close the popup                               |

The body editor uses an HTML-comment template — lines starting with
`<` or `#` are stripped before submit, and an empty body aborts.

### Review view (`Enter`)

`Enter` on a Status file, a Log commit, a PR or a stash replaces the
tab with a review: the changed files on the left by name (status
letter, `+added -deleted`, `[x]` viewed; files sharing a name get a dim
parent-directory hint) and, on the right, every file's diff as a
collapsible section — `[-] full/path +a -d` header, old and new line
numbers, only the changed words brightened, syntax colour, unchanged
stretches folded to `... N unchanged lines`. The current file's header
stays pinned at the top. Diffs are computed in-process, only for the
files you're looking at, so a 200-file PR opens instantly. Viewed
marks are saved, so a PR resumed tomorrow shows what's left.

| Key (in the review)  | Action                                        |
| -------------------- | --------------------------------------------- |
| `j` / `k`, `J` / `K` | Row / next-previous hunk                      |
| `]f` / `[f`          | Next / previous file                          |
| `zc` / `zo` / `za`, `zM` / `zR` | Collapse / expand / toggle this file, all files |
| `x` / `X`            | 20 more lines of context / no folds in this file |
| `v`                  | Mark viewed and jump to the next unviewed file |
| `/`, `n` / `N`       | Search the diff                               |
| `o` / `y`            | Open in the Editor at this line / yank the line |
| `s` / `u`, `V`       | Stage / unstage the hunk or the selected lines (work-tree reviews) |
| `h` / `l`            | File list / diff                              |
| `q` / `Esc`          | Close                                         |

A PR review diffs the merge base against the PR head; if the head
commit isn't local yet, kludge runs `git fetch origin pull/<n>/head`
(objects only — no branch is created or moved).

Out of v1 scope: per-line inline review comments from the Diff pane
(needs a diff-position → GitHub-position mapping), suggestion-block
templating inside replies, hosted-issue browsing.

### Things to test

- [ ] Edit a tracked file from outside kludge; `R` in the Git tab
      should pick it up in Status.
- [ ] `s` to stage, `c` to commit; verify with `git log` outside.
- [ ] `Enter` on a branch you're not on to check out; `y/N` confirm
      should appear if you have uncommitted changes.
- [ ] With several files modified, `A` should stage them all; the title
      bar should read `staged N | unstaged 0`.
- [ ] In a repo with open PRs on GitHub, `H` should populate the popup;
      `Enter` shows the detail; `c` opens `$EDITOR`, save → comment
      lands on the PR.

## Tab 3 — HTTP

A request builder: collection sidebar on the left, method + URL bar on
top, tabs in the middle for params / headers / body / auth, response
pane (status / headers / body) underneath. `]` / `[` - and only they -
move between the sidebar, the request and the response; arrows and `h`
/ `j` / `k` / `l` move inside the area you are in (rows, the request's
sub-tabs, a table's key / value column, the response sideways).
`Tab` / `S-Tab` switch the sub-tabs of the request or response pane.

**Request tabs.** `Enter` / `o` on a request opens it in a tab in the
strip above the URL bar (or focuses the tab it is already in), up to
12; `gt` / `gT` switch, `x` closes (asking when it has unsaved edits,
marked `+`). The strip comes back in the next session started in the
same directory.

**Editors.** The body, GraphQL query and variables and the scripts open
in kludge's vim buffer, the size of the request pane, highlighted as
JSON / GraphQL / JavaScript / Python / by `Content-Type`: `=` re-indents
JSON at 2 spaces, `:w` applies (a JSON body that doesn't parse is still
applied and the status says where), `:q` / `Esc` close.

**Response view.** `f` gives the response the whole tab. JSON is
pretty-printed (key order kept) and folds with `za` / `zM` / `zR`; `/`
searches the whole body (`n` / `N`, the count in the title); `y` copies
the line (or a `V` selection), `Y` the body, `yh` the headers; `o`
opens the body in the Editor tab as a scratch buffer, `s` saves it to a
file. The view is windowed, so a 2 MB response scrolls like a small one.

Body kinds: `None` / `Raw` / `JSON` / `Form` / `Multipart` / `GraphQL`.
`t` / `T` cycles forward / backward.

- **GraphQL** splits the body pane into query (top 2/3) + variables
  JSON (bottom 1/3). `q` (or `Enter`) edits the query, `v` edits
  the variables. Send auto-forces POST + `application/json` and
  wraps the body as `{"query":..., "variables":...}` — the
  method-picker selection stays put so flipping body kind doesn't
  clobber it.
- **WebSocket** — pick `WS` from the method picker. Send opens a
  streaming session via `tokio-tungstenite` (rustls). Response pane
  becomes a transcript (`> sent` / `< received` / `- system`).
  Bottom input bar: `i` to type, `Enter` to send, `Esc` to leave
  input mode, `x` to close the socket.

Collections hold folders and requests. In the sidebar: `n` / `N` new
request / folder, `c` clone, `r` rename, `m` move (a picker), `d`
delete, `J` / `K` reorder, `y` / `p` copy a request into any
collection, `v` the collection's vars (a grid under the tree).
**Import** with `I` (or `kludge http import <path> [--link]`): a Bruno
collection folder (its `environments/*.bru` into the same-named
profiles' `[http]` part, existing keys kept), a Postman v2.1 export, an
OpenAPI 3 file, an Insomnia v4 export or a HAR 1.2 file, detected by
content. A Bruno folder can stay **linked**: `R` re-reads it
(`refreshed <name>: +added ~updated -removed`, your history kept),
`[http] watch_linked = true` re-reads it when its files change, and
kludge never writes into it. `X` exports a collection as a new Bruno
folder, a Postman v2.1 collection or an OpenAPI 3 document.

**Inheritance.** A collection and each folder carry auth, headers and
vars their requests inherit: `e` on one in the tree edits them as
`.bru` text (a Bruno folder's `collection.bru` / `folder.bru` import
them). A request whose auth is `Inherit` uses the innermost folder's,
else the collection's; inherited headers go out unless the request sets
the same name; folder vars sit between the collection's and the
profile's. The request pane shows what is inherited dimmed, `(from
<folder>)`.

**Checks and the runner.** The `Assert` sub-tab holds one check per
line - `status == 200`, `time < 500ms`, `body.items[0].id exists`,
`headers.x-id matches ^\d+$` - run with every response (the status line
says `checks 3/4`). `Enter` on a folder or collection (then `y`) runs its
requests in order and shows a pass / fail table with the total time;
`Esc` cancels, `gr` reopens the results (the last 20 runs are kept).
`o` instead of `y` sets iterations, a CSV / JSON data file (a row's
columns become `{{vars}}` for one iteration), a delay and bail; `s` in
the table saves a JUnit XML or JSON report. `kludge http run
<collection[/folder]> [--data rows.csv] [--report out.xml]` does the
same from a shell and exits 1 when a step failed.

**Auth, TLS, cookies, history.** Auth kinds: Bearer, Basic, API key,
OAuth 2.0, Digest (MD5 / SHA-256), NTLM (v2) and AWS SigV4. A profile's
`_client_cert` / `_client_key` / `_ca_cert` give mutual TLS and a
private CA. `C` in the tree opens the profile's cookie jar (edit, add,
delete, clear; values masked until `v`). The history (`'`) keeps each
send's request and response: `/` searches it, `f` filters by
collection, `Enter` loads both back, and `D` on a response diffs it
against an earlier one or a saved example.

**cURL and response tools.** `yc` copies the request as a `curl` command
(vars and secrets resolved); a `curl` pasted into the URL field fills
the request, and `kludge http import --curl '<cmd>'` adds one to a
`curl` collection. In the response: `.` narrows JSON to a path
(`.data.items[0]`), `x` puts the value on the line into a profile var,
`+` saves the response as a named example and `D` diffs the current one
against an earlier response or an example; `yC` copies the request as
fetch / Python requests / HTTPie / Go / Rust code. Chunked and SSE bodies render as they arrive (an elapsed
counter; `Esc` stops). A profile's `[http]` part can set `_timeout_ms`,
`_redirects`, `_proxy`, `_tls_verify`, `_client_cert`, `_client_key` and
`_ca_cert` for every request. Scripts stay
external: `node` / `python3` from `$PATH`.

Collections, history, and OAuth tokens persist in the store under
`http/*` tables (the history `/` searches response bodies too, through
the store's full-text index). `{{KEY}}` resolves from the terminal's **HTTP
profile** - its `[http]` part, then its `[env]` part - falling back to
a `shared` profile, then the collection's vars. The HTTP profile
follows the app profile (`profile:<name>` in the tab bar) unless you
pin another: in the sidebar's **Profiles** view (`E` from anywhere, or
`H` / `L` in the sidebar) `Enter` sets the **app** profile, `s` pins
an HTTP-only one (marked `*`; the tab bar then shows `profile:dev
http:qa`), `=` follows again - the view's last line always lists these
keys - and the grid below edits the vars - the same grid as the
Settings tab; secrets show as `********`. See
[`docs/guides/profiles.md`](docs/guides/profiles.md).

Detail: [`docs/guides/http.md`](docs/guides/http.md).

## Tab 4 — Cloud

Valkey, S3 and DynamoDB (addon, feature `tab-cloud`, default-on). Three
views - `1` Valkey, `2` S3, `3` DynamoDB (`<leader> N` still jumps tabs) -
each three panes: the top-level list on the left (Valkey namespaces,
buckets, tables), the drill-down in the middle (keys with type and TTL,
prefixes and objects, items), the detail on the right (the HTTP tab's
response viewer), and a status row with the profile, region,
credential state (`logging in (CLOUD_LOGIN_CMD)...` / `static` /
`token 42m left` / `token 42m left (stored)` / `login failed` /
`not configured`) and
the last note or error. No AWS SDK: S3 and DynamoDB are signed HTTPS
(SigV4, built in), Valkey is RESP over TCP / TLS. Full guide:
[`docs/guides/cloud.md`](docs/guides/cloud.md).

It reads the active profile's **env** part (the `http` part is the
fallback for a key the env part lacks):

| Key | For |
| --- | --- |
| `AWS_REGION` | every AWS call (also `AWS_DEFAULT_REGION`) |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN` | static credentials (the token is optional) |
| `CLOUD_LOGIN_CMD` | the account login: a command printing AWS [credential-process](https://docs.aws.amazon.com/sdkref/latest/guide/feature-process-credentials.html) JSON (`AccessKeyId`, `SecretAccessKey`, `SessionToken`, `Expiration`), run via `sh -c` with the profile's env part, 60 s timeout |
| `CLOUD_USER`, `CLOUD_PASSWORD`, `CLOUD_ROLE`, `CLOUD_ACCOUNT` | fill the command's `{user}` `{password}` `{role}` `{account}` (`{region}` is `AWS_REGION`), shell-quoted; `CLOUD_TOKEN_TTL_MIN` (55) when it prints no `Expiration` |
| `VALKEY_URL` | `redis://[user:password@]host:6379[/db]`, `rediss://` for TLS - wins when set |
| `VALKEY_HOST`, `VALKEY_PORT`, `VALKEY_USER` | ElastiCache IAM auth instead (a SigV4 token from the AWS credentials); `VALKEY_CACHE`, `VALKEY_SERVERLESS`, `VALKEY_TLS` optional |
| `S3_ENDPOINT`, `DYNAMODB_ENDPOINT` | optional: MinIO / LocalStack / DynamoDB Local |

Every profile already has `AWS_REGION`, `CLOUD_LOGIN_URL`, `CLOUD_USER`, `CLOUD_PASSWORD`,
`CLOUD_ROLE`, `CLOUD_ACCOUNT` and `CLOUD_LOGIN_CMD` in its
env part, empty (empty = unset). Until the keys a view needs are set, it
lists them instead - and `e` there opens the profile in the Settings tab.

**Valkey connections** live in the app too (table `cloud/valkey`): the
Valkey view's left pane lists the profile's own (`profile`, from
`VALKEY_URL` / `VALKEY_HOST`), then the stored ones, then - once
connected - the namespaces. `n` adds one (name, url, auth `url` - the
credentials are in the url - or `aws` - `host:port` /
`rediss://[user@]host:port`, the AUTH token signed with the profile's
AWS credentials), `e` edits, `d` removes, `Enter` connects this
terminal (`@`, and `valkey:<name>` on the status row). From a shell:
`kludge cloud valkey list | add <name> <url> [--aws] | rm <name>`;
`kludge cloud check --valkey <name>` / `--all-valkey` probes them.
The login is automatic: entering the tab (or changing its profile)
starts it on a worker when no valid credentials are held, the first
listing waits for it, and it runs again by itself once under five
minutes remain. Credentials are never shown. Temporary credentials from
`CLOUD_LOGIN_CMD` are stored until they expire (table `cloud/creds`,
like `~/.aws/cli/cache`; the store directory is `0700`), so every
terminal and a restart reuse one login; `kludge cloud logout [profile]`
(or `--all`) removes them. Static keys are never written.

`kludge cloud check [profile]` tests a profile from the shell: it
resolves the credentials (printing the source and expiry - `stored,
54m left` when a stored set is used - never a value) and runs S3
`ListBuckets`, DynamoDB `ListTables` and Valkey `PING` + `INFO server`,
one `ok` / `fail: <error>` / `skip` line each with timings; exit 1 when
a configured service fails. No server needed; a fresh login's set is
stored, nothing else is written.
`kl cloud s3 ls | s3 get | ddb ls | ddb scan | ddb get | valkey keys |
valkey get | vault ls` read the same data from the shell (read-only,
`--json`, `--profile`; `vault ls` prints paths, never values; see
`docs/guides/cloud.md`).

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `1` - `5`      | Valkey / S3 / DynamoDB / Vault / Lambda view (see `docs/guides/cloud.md`) |
| `]` / `[`      | Next / previous pane (left, middle, detail) |
| `j` / `k`, `g` / `G`, `PgDn` / `PgUp` | Move in the pane; `G` in the middle keeps loading pages (`Esc` stops) |
| `Enter` / `l`  | Drill in: a namespace / bucket / table, a prefix, a key / object / item |
| `h` / `Backspace` | Up a prefix; at the top, back a pane (cursor and scroll kept) |
| `/`            | Filter live: names, DynamoDB items by any attribute; Valkey `Enter` also sets `SCAN MATCH` |
| `?`            | Valkey: search the listed keys' values (`[cloud] value_search_max_keys`, 2000; `Esc` cancels; `F1` is help here) |
| `y` / `Y`      | Copy the row or the line / `V` range; the whole value |
| `s`            | Export: an object's body; items as JSON lines or CSV; keys as JSON `{key, type, ttl, value}`; a prefix listing as CSV - never over a file without `y` |
| `R` / `m`      | Re-read the pane / the next page (also at the end of the list) |
| `D` / `P`      | Delete / put (an S3 object from a local file, a DynamoDB item as JSON) - only with `[cloud] allow_writes = true`, and always `y/n` |

The detail has the response viewer's keys: `z` folds, `/` + `n` / `N`,
`V`, `f` full size, `.` JSON path filter, plus `r` (a DynamoDB item as
stored, `{"S": ..}`) and `m` (an S3 object's next 1 MB; objects open
with their first 1 MB). Counts read `1000 of ?` until the last page is
in. Every list and body is drawn a window at a time, so a 10k-key scan
or a 16 MB object scrolls as fast as ten lines.

## Tab 5 — Notes

Two views, named across the tab's top: **Notes** and the **DB**
browser ([below](#the-db-view-2-in-the-notes-tab)) - `1 Notes | 2 DB`;
`1` / `2` switch, `]` / `[` cycle (while nothing is typed; `3`..`9`
still jump tabs).

Vector- and full-text-searchable markdown notebook (`/` is full text
over titles and bodies, ranked, with a snippet). Notes are persisted as
rows in the store's `notes/items` table with payloads `{ title, body_md,
tags, pinned, category, attachments, created_at, updated_at }`. The
inline editor is the standard `kludge_buffer::Buffer` with vim
modes.

The detail pane also shows a **`<- backlinks (N)`** footer listing
every note that references the focused one via `[[link]]`. The
index is built case-insensitively (so `[[alpha]]` reaches a note
titled `Alpha`) and deduped per source, so a note that mentions
the same target twice still appears once. Full guide:
[`docs/guides/notes.md`](docs/guides/notes.md).

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `k`      | Move cursor in the list                 |
| `n` / `e` / `d`| New / edit / delete (`y/N` confirm)     |
| `R`            | Reload from store                       |
| `/`            | Substring filter on title               |
| `t`            | Tag-filter prompt (substring on tags)   |
| `C`            | **Category** filter (substring on the slash-delimited path; assign via front-matter) |
| `s`            | Vector search prompt                    |
| `P`            | Toggle pin (`*` marker) — pinned notes sort to the top |
| `f`            | Follow first `[[wiki-link]]` in the body |
| `E`            | Bulk-export every note as `<slug>.md` to a typed directory |
| `i`            | **Attach image** — prompt for a file path (≤ 8MB); decoded to capture format + dims; bytes stored in the sibling `notes/images` KV table; a `![alt](kludge://image/<id>)` ref is appended to the body |
| `da`           | **Detach** chord — `0`-`9` removes the Nth attachment and strips its body ref |

Front-matter syntax (optional; merged with prior values on save —
absent fields preserve what was there):

```markdown
---
title: My Note
category: work/projects/X
tags: [urgent, side-project]
pinned: true
---

# My Note

Intro text.
![screenshot](kludge://image/abc123)
Outro text — move the line above anywhere in the body and the
image follows.
```

Image refs must be on their own line (leading whitespace OK).
Mid-sentence refs fall through as plain text.

On chat startup, kludge runs a one-shot migration: any note with
attachments but no body refs gets `![alt](kludge://image/<id>)`
lines injected so existing image-only notes render correctly.

### The DB view (`2` in the Notes tab)

The DB browser lives inside the Notes tab now: `1 Notes | 2 DB` across
the tab's top, `2` shows it, `1` comes back, `]` / `[` cycle (they are
characters while a prompt is typing). The bottom row always lists the keys that work from
the pane in front, and `?` (`F1` while a prompt types) opens its help.

A browser for the embedded store (SQLite), with the few writes that
clean it up. Three columns: **Tables** (every named table on disk,
with its row count and size on disk) · **Entries** (the rows in the
focused table, paginated) · **Detail** (the value at the focused row,
decoded).

The right-hand pane decodes JSON-shaped payloads pretty-printed;
opaque binary blobs (e.g. attachment image bytes) render as
`(binary, N bytes)` plus a small hex preview. New tables that get
added later show up automatically with the same generic decoder —
no config required.

| Key                  | Action                                          |
| -------------------- | ----------------------------------------------- |
| `j` / `k`            | Move cursor in the focused column               |
| `h` / `l` (or `Tab` / `S-Tab`) | Move focus between Tables / Entries / Detail |
| `Enter`              | Tables: open the table's entries; Entries: the row's detail |
| `g` / `G`            | Top / bottom of the focused column              |
| `R`                  | Re-discover tables + reload the focused one     |
| `M`                  | Load more (next 100 keys, or 2× top-K in vector mode) |
| `/`                  | Inline filter on the focused table's keys (Esc cancels) |
| `v`                  | Vector-search prompt (top-K cosine over indexed chunks) |
| `Enter` (vector)     | Open the selected chunk's file in the Editor tab |
| `d` (Entries)        | Delete the selected row (`y` confirms)          |
| `D`                  | Drop the focused table: type its name (`y`/`n` when empty). `config/docs` and `env/profiles` are refused here |
| `C`                  | Compact the focused table: merge files, prune old versions |
| `?` (`F1` in a prompt) | Help: every DB key                            |
| `1` / `2`, `]` / `[` | Back to Notes / the DB view; cycle them         |

Every write runs off the render path. A delete leaves free pages in the
file (its bytes overwritten), so `C` (or `kludge db compact`) is where
the space goes back to the file system. The same from a shell:

| Command | Does |
| ------- | ---- |
| `kludge db list` | Tables, rows, bytes; the total; the full-text indexes and the file's size |
| `kludge db delete <table> <key> [--prefix]` | Delete a row (or every row whose key starts with `<key>`) |
| `kludge db drop <table> [--force]` | Drop a table; one with rows needs its name typed; `config/docs` / `env/profiles` need `--force` |
| `kludge db compact [table]` | Compact one table, or all |
| `kludge db clear-history [config\|profiles\|http] [--keep N]` | Keep the newest N (5) history rows per document / profile / of the HTTP log |
| `kludge db clear-index` | Empty the coder index (`!index` rebuilds it) |
| `kludge db vacuum` | Remove table directories with no readable version |

Destructive commands print what they will do, then want `y` typed (a
terminal) or `--yes` (a script). With a server running they run
through it. Guide: [`docs/guides/db.md`](docs/guides/db.md).

#### Vector search

`v` opens an inline `vector>` prompt at the top of the entries column.
Type a query, hit `Enter`, and the entries list flips to ranked chunk
hits with score, path, line range. `M` doubles top-K and re-runs.
`Esc` returns to plain browsing.

`Enter` on a hit fires `OpenInEditorTab` — the Editor tab opens (or
focuses) the file. The chunk's repo-relative path is resolved to an
absolute path by reading `repo_root` from the matching chunk record,
so this works across repos as long as the index recorded them.

#### Things to test

- [ ] Open the view (Notes tab, `L`) — Tables column should list `coder/index/{chunks,meta}`
      after a `!index` run, plus `chat/transcripts` if you've saved any.
- [ ] Move cursor in Entries — Detail should decode JSON payloads
      pretty-printed; an image-attachment row under `notes/images`
      should show a hex preview.
- [ ] `v` → type `parse error handling` (or any query) → results
      should populate within a second or two.
- [ ] `Enter` on a vector hit → flips to the Editor tab with the file
      open.
- [ ] `M` in browse mode on a big table (e.g. `coder/index/chunks`) →
      next 100 keys load.

## Tab 6 — Settings

The config documents, edited in place (addon, feature `tab-settings`,
default-on). Left: a tree of documents — `config`, `keymaps`, `debug`,
`rules`, and every config overlay (`overlay:<name>`) — plus the
profiles (`local`, `dev`, `qa`, `prod`, `sandbox`, and any you add;
the one active in this terminal is marked `*`). Right: the open document as a property
grid, one row per table and per `key = value` with its type (`str int
float bool arr tbl date`). Edits change only the value's text; the
document's comments and layout are kept byte for byte. `kludge config
edit` opens this tab when a server is running. Full guide:
[`docs/guides/settings.md`](docs/guides/settings.md).

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `k`, `h` / `l` | Move; tree / grid                 |
| `Enter`        | Edit the value in a one-line form (arrays and inline tables open raw mode); fold a table |
| `zc` / `zo` / `za` | Fold / unfold / toggle a table      |
| `a` / `A`      | Add a property (a compact `key` + TOML `value` form) / a table |
| `d`            | Delete (confirm)                        |
| `y` / `p`      | Yank the value / paste the clipboard into it; on a table, yank the whole table (sub-tables too) as TOML / merge a TOML fragment into it (`w` saves) |
| `Y` / `P`      | Yank the whole document / replace it from the clipboard (validated, `y`/`n` with the line delta, history kept) |
| `/`            | Filter keys and values                  |
| `w`            | Validate, save (history kept), reload every session |
| `R`            | Raw TOML (`:w` validates + saves, `line N: <error>` on a bad one; `:wq`; `q` / `Esc` back) |
| `u`            | History: versions with `+a -d` and a diff; `Enter` restores |

### Profiles

Named `KEY=value` sets in two parts: `[http]` (base URLs, tokens - what
the HTTP tab substitutes as `{{KEY}}`) and `[env]` (exported to what
the terminal spawns: the inline terminal, `!`, chat `!sh`, debug
launches, git / gh, the coder loop's tests; an empty value unsets).
Each terminal has its own active profile, shown as `profile:<name>` in
the tab bar; a new one starts on `[profiles] active` (`local`). Open a
profile in the tree to edit it as two foldable sections of `KEY  value
[secret]` rows. Keys whose names look like secrets (`TOKEN`,
`PASSWORD`, `API_KEY`, `DSN`, ...) are masked as `********`
everywhere; `v` reveals one in this view, `y` copies the real value.
Stored as plain rows — no encryption at rest. Full guide:
[`docs/guides/profiles.md`](docs/guides/profiles.md).

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `a` / `Enter` / `d` | Add under the cursor's section / edit / delete a var |
| `zc` / `zo`    | Fold / unfold a section                 |
| `y` / `p`      | Yank the value / paste (one line into the value; `.env` lines add every pair) |
| `V`            | Range select; then `y` (as `.env` lines), `d`, `S`, `v`, `c` |
| `S` / `v`      | Toggle secret / reveal-hide             |
| `c` / `C`      | Copy vars to another profile / clone the profile |
| `n` / `D`      | New / delete a profile                  |
| `s`            | Use this profile in this terminal       |
| `I` / `E`      | Import / export a `.env` file (`http`, `env`, or `all`) |
| `R`            | Raw `.env` mode (`# [http]` / `# [env]` markers; `:w` parses every line; a bad one is reported by number, nothing saved) |
| `u` / `w`      | History / save                          |
| `Y` / `P`      | Yank the whole profile as `.env` text with `# [http]` / `# [env]` markers (real values) / replace its vars from such text (`y`/`n` with counts) |

From a shell: `kludge profile list`, `kludge profile export <name>
[--http|--env|--all]`, `kludge profile import <name> <file|->
[--http|--env]`.

### Moving a setup to another machine

`kludge config bundle export <file|-> [--http]` writes every config
document, overlay and profile (both parts, **secrets in plain text** -
the file says so, and is written `0600`) and, with `--http`, the HTTP
collections, into one TOML file. `kludge config bundle import <file|->
[--merge|--replace] [--only config|profiles|http]` restores it: `--merge`
(the default) replaces the documents the bundle has and merges profiles
key by key; `--replace` also removes what the bundle lacks. Everything
is validated first - one bad document imports nothing and names its
line. Guide: [`docs/guides/config.md`](docs/guides/config.md).



## Tab 7 — Files

Three panes: parent dir · current dir · preview of the selection. Text
files preview with syntax highlighting, images render inline (where the
terminal supports it), SVGs are rasterized, directories show their
child listing.

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `k`      | Cursor down / up                        |
| `h` / `l`      | Up to parent / enter dir or open file   |
| `gg` / `G`     | Top / bottom                            |
| `g.` / `gh` / `-` | Repo root / home / previous directory |
| `f`            | Filter the listing live                 |
| `s` / `S`      | Cycle the sort / reverse it             |
| `b{a-z}` / `'{a-z}` | Bookmark this directory / jump (`'` lists) |
| `z`            | Size of the entry (or the marked ones)  |
| `L`            | Follow a symlink (`@` after its name)   |
| `.`            | Toggle hidden files                     |
| `R`            | Re-read directory                       |
| `e` / `E`      | Open in `$EDITOR` / promote to Editor tab |
| `o`            | Open in OS default app                  |
| `Y`            | Copy path to system clipboard           |
| `/`            | Fuzzy-grep text (files by name: `<leader> f` / `F3`) |
| `m` / `M`      | Mark / mark all - every bulk op takes the marks |
| `y` / `x` / `p`| Yank / cut / paste                      |
| `a` / `r`      | Add (`name/` for dir) / rename (bulk, in a vim buffer, with marks) |
| `dd` / `D`     | Move to the trash (with confirm)        |
| `X`            | Delete for good (type `yes`)            |

Pressing `l` on a text file drops the right pane into a modal editor —
`:w`, `:q`, `:wq`, `ZZ`, `ZQ`, `:open` (hand off to `$EDITOR`) all
work. For real editing, prefer the Editor tab.

### Things to test

- [ ] Browse into a directory you know has lots of files; preview should
      stay snappy.
- [ ] Hover over a `.png`, `.jpg`, `.svg` — image renders in the
      preview pane (terminals without inline-graphics support will show
      a placeholder; that's expected, not a bug).
- [ ] `dd` on an empty file or scratch dir; confirm the dialog, watch
      it disappear - and find it in the OS trash.
- [ ] Yank with `y` then `p` in a different directory.
- [ ] `Y` on a file, then paste somewhere else — full path arrives.

Detail: [`docs/guides/files.md`](docs/guides/files.md).

## The chat pane

Always-on. Press `i` to focus it, `Esc` to leave. `\` cycles the pane
between collapsed, normal, and maximized.

The agent can answer questions, or dispatch commands to whichever tab
is focused (e.g. *"GET this URL"*, *"open the parent directory"*).

The pane title shows the current routing decision and running token
total: `chat (focused) | route: auto-><agent> | sum 12.3k in / 4.2k out`.

### Transcript navigation

While chat is focused:

| Key             | Action                                |
| --------------- | ------------------------------------- |
| `↑` / `↓`       | Scroll one line                       |
| `PgUp` / `PgDn` | Scroll one viewport                   |
| `Home`          | Top of transcript                     |
| `End`           | Jump to bottom and re-arm auto-follow |

When you scroll up, a yellow `↓ N more · End to follow` chip pins to
the bottom-right.

### `@`-picker for ad-hoc context

While the chat input is empty, `@` opens a picker for queueing context
onto the next turn:

| Chord  | Action                                            |
| ------ | ------------------------------------------------- |
| `@p`   | Attach a system / process snapshot                |
| `@x`   | Clear all queued attachments                      |
| `@@`   | Toggle **sticky mode** — queued attachments survive across turns until `@x`/`!detach` |
| `@?`   | Show picker help in the transcript                |
| `Esc`  | Cancel picker                                     |

The status line above the input shows the queue count and a `| sticky` marker
when sticky mode is on.

### Setting up a real agent

Default config ships with one in-process **echo** agent for plumbing
tests. Real agents speak the Agent Client Protocol (ACP) — kludge
spawns their binary and talks JSON-RPC 2.0 over stdio.

Drop-in samples live in [`docs/guides/agents.md`](docs/guides/agents.md)
— paste what you need with `kludge config edit`:

| Sample         | Use case                                            |
| -------------- | --------------------------------------------------- |
| `acp-agent`    | Generic ACP-over-stdio agent template               |
| `ollama-local` | Local LLM through an Ollama ACP shim                |
| `broadcast`    | Two agents + fan-out + merge by vote                |
| `coder-loop`   | Wire planner / coder / reviewer for `!agent`        |

After editing the config:

1. In chat, run `!reload`.
2. `!agents` — confirm it shows up (`live`/`idle` per-agent).
3. `!route <name>` pins routing to it for the rest of the session.
   `!route auto` reverts.
4. Set `default_routing = "<name>"` in `[chat]` to make it the
   startup default; `!reload`.

### Common chat commands

| Command                     | Action                                                |
| --------------------------- | ----------------------------------------------------- |
| `!help`                     | List all commands in the transcript                   |
| `!agents`                   | List agents and per-agent session state               |
| `!route <name>` / `auto`    | Pin / unpin routing                                   |
| `!broadcast`                | Toggle one-shot fan-out                               |
| `!attach <path>`            | Queue a file for the next turn                        |
| `!file <p>[:s[-e]]`         | Read file (with line range) into next-turn context    |
| `!grep <pattern>`           | Run `rg` (or `grep -rn`); attach output               |
| `!sh <cmd>`                 | Run `sh -c <cmd>`; attach `cmd / exit / stdout / stderr` |
| `!ctx`                      | Dump active tab's context into the transcript         |
| `!reload`                   | Re-read the config documents                          |
| `!cancel`                   | Send `session/cancel` to every live agent             |
| `!save <name>` / `!load`    | Persist / restore transcripts                         |
| `!apply [--yolo]`           | Execute the most recent plan (gates per-step on y/n)  |
| `!index [path] [--reset]`   | Walk + embed the repo for RAG. Also captures a directory map. |
| `!search <query>`           | Cosine top-k snippets over the indexed repo           |
| `!tree`                     | Show the directory map captured by the last `!index`  |
| `!agent [--dry] <utt>`      | Run the full coder loop                               |
| `!runs` / `!run <id>`       | List persisted coder runs / dump one in full          |
| `!resume [id]`              | Resume an in-flight coder run after a restart (defaults to newest) |
| `!plan-deps`                | Dump the active plan's parallelism-eligible step groups |
| `!ship <path…>` / `--modified` / `--staged` / `--since <ref>` / `--last <N>` | Test+format pass over one file, an explicit list, or a git-derived batch. Single-file form is bound to `<leader> t s` in the Editor tab. |
| `!skip` / `!unskip`         | Mark / unmark steps from the pending plan             |
| `!usage` / `!cost`          | Per-agent token totals (session)                      |

Full reference: [`docs/guides/chat.md`](docs/guides/chat.md).

### Coding-agent loop (one-time setup)

```sh
ollama serve &
ollama pull nomic-embed-text       # embedding model for the index
# uncomment a real ACP agent: kludge config edit
cargo run
# in chat (press i):
!reload
!index            # walks the repo, embeds chunks, captures a directory map
!tree             # eyeball the captured map
!agent <what you want kludge to do>
```

`!index` does two things in one pass: it embeds text-file chunks into
the store's vector table (drives `!search` + the `!agent` retrieval),
and it captures the full directory layout (drives `!tree` and gets
injected into the planner's system context so the agent knows the
repo shape). Re-runs are incremental — only changed files are
re-embedded.

What `!agent` gets you in v1:

- **Multi-hop retrieval** (default; toggle via `[coder]
  multihop_retrieval`). First search → mine declared symbols from
  the top hits → re-embed `<query> <symbol …>` → merge. Catches
  call sites of types the original query didn't name explicitly.
- **Resumable runs.** State is checkpointed to the `coder/runs`
  table after the plan is parsed and again before each step's
  coder-agent dispatch. If kludge dies, `!resume [id]` (default:
  newest in-flight) rebuilds the run and re-dispatches at the saved
  step. Startup lists any in-flight records.
- **AST-based Rust lints.** `[[lints]]` entries can opt into
  `ast = "rust/unwrap-call"` or `ast = "rust/panic-macro"` to flag
  production-only `.unwrap()` / panic-family macros (scoped past
  `#[cfg(test)]` / `#[test]`). See
  [`docs/guides/rules.md`](docs/guides/rules.md).
- **Step-DAG analysis.** Plan render annotates steps with their
  parallelism group (`[g1]`, `[g2]`...); `!plan-deps` dumps the full
  breakdown. Actual concurrent dispatch is deferred — single-stream
  agents would queue prompts anyway — but the groups are the
  substrate.

Walkthrough: [`docs/guides/coder.md`](docs/guides/coder.md).

## Inline terminal

Backtick (`` ` ``) cycles a real shell terminal through hidden →
normal → maximized in the chat slot. State is preserved across cycles,
so you can leave a long-running command going while you flip back to a
tab.

Use it for quick `git`, `cargo`, `ls -la` checks without exiting kludge.
For something that needs the full terminal, use `!` instead — that
suspends the whole app to `$SHELL`.

Detail: [`docs/guides/terminal.md`](docs/guides/terminal.md).

## System / process popup

`~` from any tab pops a modal overlay: CPU% and used-memory% sparklines
across the last 60 samples (1 s tick), load averages, total/used
memory, and a search-filterable list of processes sorted by CPU.

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `k`      | Select next / previous process          |
| `/`            | Filter mode (name / pid / cmd)          |
| `K`            | SIGTERM the selected process (`y/N` confirm) |
| `g`            | Swap which sparkline is highlighted     |
| `~` / `Esc`    | Close                                   |

The sampler runs once per second whether the popup is open or not, so
opening it is instant.

## Configuration

The `config` document is created with defaults on first run; edit it
in the Settings tab or with `kludge config edit` (validated before it
is saved; the last 20 versions are kept). Common keys:

```toml
[chat]
attach_active_tab = true     # auto-attach focused tab's context to each turn
default_routing   = "auto"   # "auto" | "broadcast" | "<agent name>"

[router]
mode     = "rules"           # "rules" | "embeddings"
fallback = "<agent name>"    # optional: re-prompt this agent on timeout

[editor]
leader       = "space"       # any single character
line_numbers = "absolute"    # "absolute" | "relative" | "off"

[git]
repos = ["~/source", "~/work"]

[[agents]]
name        = "echo"
kind        = "in-process"
description = "bounces input back; useful for plumbing tests"
```

Override paths via:

- `KLUDGE_DB_PATH=…`     — the database file (config included)
- `KLUDGE_CONFIG_PATH=…` — an override *file* that wins over the stored
  `config` document (tests and isolated daemons; likewise
  `KLUDGE_DEBUG_CONFIG` and `KLUDGE_RULES_PATH`)

Full schema: [`docs/guides/config.md`](docs/guides/config.md).

## Where things live on disk

| Path                            | What                                            |
| ------------------------------- | ----------------------------------------------- |
| `~/.kludge/kludge.db`           | The store (SQLite): the config documents (`config`, `keymaps`, `debug`, `rules`, `profile:<name>`, with history), HTTP, transcripts, workspaces, coder index, notes + `notes/images` blobs, `coder/runs` |
| `<repo>/.kludge/rules.toml`     | Optional — coder-loop rules (project-level, checked in) |
| `~/.kludge/models/`             | Bundled embedding model (`kludge fetch-models`) |
| `~/.kludge/run/`                | Server socket + pid                             |
| `~/.kludge/server.log`          | Daemon stdout/stderr                            |
| `~/.kludge/imported/`           | Pre-v3.8 `*.toml` files, moved here after their one-time import |
| `~/.kludge/dap.log`             | DAP / panic log — first place to look when something misbehaves |

`kludge.db` is auto-created on first launch - except over a store this
build no longer reads: a 3.x `~/.kludge/lance/` (or a pre-v2 sled
`~/.kludge/db/`) with no `kludge.db` stops the start with a line naming
v6.0.1, the last release that converts it - see
[docs/guides/db.md](docs/guides/db.md#upgrading-from-3x-the-migration-and-its-backup);
a config document you never
saved loads its built-in default. Sample `[[agents]]` / routing / rules snippets are in
[`docs/guides/agents.md`](docs/guides/agents.md) and
[`docs/guides/rules.md`](docs/guides/rules.md).

To inspect what's actually persisted, open the **DB view** inside
kludge (the Notes tab, `5`, then `L`) — a store browser that
discovers tables automatically.

If kludge ever gets into a weird state, deleting `~/.kludge/kludge.db`
(with its `-wal` / `-shm` files) is safe — you'll lose saved transcripts, named workspaces, notes,
and the coder index, but the binary will recreate the database on
next launch. Don't delete it while kludge is running.

## Troubleshooting

### kludge starts up to a black or garbled screen

- Make sure your terminal window is at least ~100 cols × 30 rows.
- Try a different terminal emulator — some older or minimal terminals
  don't render well. Use any modern truecolor terminal.
- If you're inside a multiplexer with `TERM` unset, try
  `TERM=xterm-256color cargo run --release`.

### "build fails" on first run

- Run `rustup update` and try again — kludge needs Rust 1.85+.
- On Linux you may need `pkg-config` and `libssl-dev` (or
  `openssl-devel`) for HTTP/TLS dependencies. The release build uses
  rustls so this is rare.
- If a *specific* crate fails, file an issue with the full error
  output.

### Files tab `/` does nothing

- It requires `fzf` on `$PATH`. `which fzf` to confirm; it also needs
  `rg` *or* `grep`.
- If the fuzzy-finder exits without a selection (Esc), the key is a
  no-op — that's expected. (`f` is the in-directory filter now, no fzf.)

### Editor: no diagnostics on a `.rs` / `.ts` / `.py` / `.go` file

- Check the language server is on `$PATH`: `which rust-analyzer`,
  `which gopls`, etc.
- LSP startup can take 5–15 s on first open; give it a moment.
- If the workspace root looks wrong, kludge walks up from the file
  looking for `Cargo.toml` / `package.json` / `.git`. No marker → no
  workspace → no LSP.
- LSP failures are silent on purpose (the editor still works as a
  plain modal editor). Re-launch with
  `RUST_LOG=async_lsp=debug cargo run --release` for details.

### Git tab says "no repos found"

- `[git] repos = [...]` (`kludge config edit`) is empty or none of
  the listed paths actually contain a `.git`.
- Hidden dirs, `node_modules`, `target`, `build` are skipped during
  the scan. If your repo is nested under one of those, point at it
  directly: `repos = ["~/path/to/specific/repo"]`.
- After editing the config, **press `r`** in the Git tab — no need to
  restart.

### Chat: "agent xyz: connection refused" / hangs

- For ACP agents, `which <command>` to confirm the binary is on
  `$PATH`. The `command` array in `[[agents]]` is run literally.
- `!reset` drops the cached session so the next prompt re-spawns.
- `!cancel` aborts every in-flight session.
- For `!index` / embeddings, the embedding service (`ollama serve`)
  must be running and the model must be pulled
  (`ollama pull nomic-embed-text`).

### Inline terminal opens but is blank

- Backtick toggles between hidden / normal / maximized — you might
  have skipped past the size you wanted. Press it again.
- The shell defaults to `$SHELL` falling back to `/bin/sh`. If
  `$SHELL` points at something missing, the pty will fail silently.

### "I deleted a file with `dd` and want it back"

`dd` / `D` move to the OS trash (`~/.Trash` on macOS, the XDG trash
elsewhere) - restore it from there. `X`, and `dd` with `[files] trash =
false`, delete for good: then use a filesystem snapshot or git.

### kludge ate my keystrokes / focus is stuck

- `Esc` exits most modal states. If chat is focused, `Esc` returns to
  the tab.
- If the inline terminal is open and grabby, `` ` `` toggles it.
- Last resort: `q` quits cleanly. Force-quit with another window:
  `pkill kludge`.

## Known limitations & rough edges

- **HTTP tab** is mostly UI scaffolding. Sending requests works;
  saving collections and environments doesn't yet.
- **Editor**: LSP positions assume UTF-8 == UTF-16 code units. Files
  with non-BMP characters (emoji, some CJK) will produce incorrect
  diagnostic ranges. ASCII / BMP source is fine.
- **Editor**: code actions only apply edits targeting the active
  buffer (cross-file `WorkspaceEdit::changes` are surfaced as a skip).
  No `Command`-only actions (those need `workspace/executeCommand`,
  not wired). No `document_changes` (newer-style versioned edits).
- **Git tab**: no hunk-level staging, no interactive rebase, no
  conflict resolution UI, no stash management, no hosted-PR/issue
  integration.
- **Files tab editor**: best for quick edits. The Editor tab is the
  real one.
- **No `Ctrl-*` shortcuts**, ever — the multiplexer would eat them.
- **No undo** for destructive Files-tab operations (delete, rename,
  cut+paste collisions).
- **Windows** is not tested. Probably broken; PRs welcome.
- **Image preview** quality depends on terminal: terminals with
  inline-graphics protocols render images directly; everything else
  shows a placeholder.

## Tips & gotchas

- **`?` always knows**. The help overlay updates with context — if
  you're not sure what a key does *here*, hit `?`.
- **`<leader>` defaults to `space`.** Set it to anything else with
  `[editor] leader = "<char>"`. `<space>` motions in normal mode
  still work; the leader only intercepts when followed by a
  leader-aware key.
- **`?` is search-backwards in normal mode.** Inside the editor, `?`
  triggers search instead of the help overlay. Use `:help` (or `:h`)
  to pop the overlay from inside a buffer.
- **`!` to suspend** is much friendlier than `Ctrl-Z` — kludge
  cleanly releases the alternate screen + raw mode, you get your
  shell back, `exit` returns you exactly where you were.
- **Workspaces are persisted in the embedded store** —
  deleting `~/.kludge/kludge.db` wipes them. Saved transcripts, notes,
  attachments, and the coder index all live there too.
- **The chat agent can drive tabs.** Try `i`, then "open the parent
  directory" while focused on the Files tab. Whether this works
  depends on the configured agent.
- **Don't delete `~/.kludge/kludge.db` while kludge is running.** Quit
  first, then nuke it.

## FAQ

**Q: Is this production-ready?**
No. Treat it as a hobbyist tool. Filing bugs is welcome.

**Q: Why not just use separate single-purpose tools for each of these?**
You probably should. kludge exists because keeping all of them in
one process with one chat agent is a UX I wanted.

**Q: Does it work over SSH?**
Yes, as long as your local terminal supports the rendering. Image
previews require a terminal with an inline-graphics protocol reaching
through the SSH session.

**Q: Does it work inside a terminal multiplexer?**
Yes — that's the primary use case. There are deliberately no
`Ctrl-*` shortcuts so it doesn't fight the multiplexer.

**Q: Can I use modal keybinds in chat?**
No. Chat input is a plain readline-ish field today. The Editor and
Files-tab editor use real modal editing.

**Q: Why "kludge"?**
Because it is one. The name's an accurate hazard label.

## Filing a useful bug report

Open an issue at <https://github.com/dhishumb/kludge/issues>. The
faster I (or anyone) can reproduce, the faster it gets fixed.

Please include:

1. **What you did** — exact keys / commands, in order.
2. **What you expected** — even if it seems obvious.
3. **What happened** — error message, screenshot/recording if visual.
4. **Environment**:
   - `kludge --version` (or the commit SHA you built from)
   - OS + version (`uname -a`)
   - Terminal emulator + version
   - Inside a multiplexer? (which one, version)
   - Rust version (`rustc --version`)
5. **Logs**: relaunch with
   `RUST_BACKTRACE=1 RUST_LOG=kludge=debug,async_lsp=debug cargo run --release`
   and paste the relevant tail.
6. **Config**: `kludge config export` if it's relevant. Redact API
   keys.

For visual / layout bugs, a terminal recording (`asciinema rec`) or a
screenshot of the broken state is gold.

## Going deeper

| Path                                              | What lives here                                |
| ------------------------------------------------- | ---------------------------------------------- |
| [`docs/USER_GUIDE.md`](docs/USER_GUIDE.md)        | Earlier user guide; this README is the up-to-date one |
| [`docs/guides/files.md`](docs/guides/files.md)    | Files-tab walkthrough                          |
| [`docs/guides/http.md`](docs/guides/http.md)      | HTTP-tab walkthrough                           |
| [`docs/guides/profiles.md`](docs/guides/profiles.md) | Profiles (`[http]` / `[env]`), what gets the env, secrets, `.env` import / export |
| [`docs/guides/settings.md`](docs/guides/settings.md) | Settings tab                                |
| [`docs/guides/db.md`](docs/guides/db.md)          | DB tab + `kludge db`: sizes, deletes, compaction |
| [`docs/guides/chat.md`](docs/guides/chat.md)      | Chat pane + multi-agent setup                  |
| [`docs/guides/coder.md`](docs/guides/coder.md)    | `!agent` coding-agent loop                     |
| [`docs/guides/indexing.md`](docs/guides/indexing.md) | `!index` / `!search` repo RAG               |
| [`docs/guides/rules.md`](docs/guides/rules.md)    | `rules` document / `rules.toml` schema         |
| [`docs/guides/terminal.md`](docs/guides/terminal.md) | Inline shell terminal                       |
| [`docs/guides/config.md`](docs/guides/config.md)  | Every key in the `config` document; bundles    |
| [`docs/guides/agents.md`](docs/guides/agents.md)  | Sample `[[agents]]` + routing config           |
| [`docs/guides/keybindings.md`](docs/guides/keybindings.md) | One-page keybinding cheatsheet         |
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)    | Module diagram, data flow                      |
| [`docs/AGENTS.md`](docs/AGENTS.md)                | Multi-agent chat design + phased rollout       |
| [`docs/CODER.md`](docs/CODER.md)                  | Coding-agent layer plan                        |
| [`docs/RELEASING.md`](docs/RELEASING.md)          | Cutting a tagged release (maintainer cheat-sheet) |

## Repo guide

| Path                       | What lives here                                  |
| -------------------------- | ------------------------------------------------ |
| `src/`                     | App source. Tabs under `src/tabs/<name>/`.       |
| `CLAUDE.md`                | Project guidance for AI contributors.            |
| `.claude/agents/`          | Specialist sub-agents used during development.   |
| `.claude/skills/add-tab/`  | Step-by-step for adding a new tab.               |

## License

Copyright (c) Vikram Gupta <dhishumb@users.noreply.github.com>

This project is licensed under the MIT license ([LICENSE] or
<http://opensource.org/licenses/MIT>).

[LICENSE]: ./LICENSE
