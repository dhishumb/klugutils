# Security

What plyterm keeps, who can read it, and every way data leaves it. Kept
to the shared baseline for the dhishumb tools (dependencies, data at
rest, files and sockets, egress). Update this page in the same commit as
any change that adds a row.

## Dependencies

`scripts/audit.sh` runs `cargo audit --deny warnings` and is a release
gate (`docs/RELEASING.md`, step 0). It passes with 0 vulnerabilities.

The warnings it is allowed to skip, all listed in `.cargo/audit.toml`,
come from the GPU text stack (glyphon 0.6, wgpu 22, cosmic-text 0.12,
winit). Clearing them means moving that stack to new majors, which is a
renderer rewrite of its own:

| Advisory | Crate | Kind | Why it stays |
| --- | --- | --- | --- |
| RUSTSEC-2024-0436 | paste | unmaintained | proc-macro, build time only (metal ← wgpu-hal 22) |
| RUSTSEC-2026-0206 | rustybuzz | unmaintained | cosmic-text's shaper; parses only fonts installed on this machine |
| RUSTSEC-2026-0192 | ttf-parser | unmaintained | fontdb, ab_glyph (winit's Wayland decorations), our glyph-coverage probe; same input |
| RUSTSEC-2026-0253 | lru | unsound | in `LruCache::pop` with a panicking key; glyphon calls only `peek_lru` / `pop_lru` |
| RUSTSEC-2026-0002 | lru | unsound | in `IterMut`; glyphon never iterates mutably |

There is no bundled C library apart from what the Rust crates build.

## Data at rest

Everything lives under `~/.ply` (or `$PLY_STATE_DIR`, `$XDG_DATA_HOME/ply`,
`$XDG_CONFIG_HOME/ply`). Directories are `0700` and files `0600`. `ply`
and `plyd` put that back on every start (a hot-swap counts), recursively,
without following symlinks, so files an older build or a person left
readable are fixed too.

| Path | Holds |
| --- | --- |
| `state.redb` | every session's layout, cwds, pane names, and each pane's screen and scrollback |
| `checkpoints/<name>/` | copies of `state.redb`, `config.toml`, `last_session` |
| `ai_history/<session>.jsonl` | the AI sidecar's conversation, questions and answers |
| `run/sock` | the daemon socket (`0600`, in a `0700` dir) |
| `run/ctx-<pane>.txt` | the last 40 lines of a pane, for the AI sidecar; removed on a cold daemon start |
| `run/ai-diff-*.patch` | diffs the AI proposed, for the viewer; removed on a cold daemon start |
| `run/keymap.txt` | the key bindings, for the AI sidecar |
| `shell/` | zsh integration files (`ZDOTDIR` shim) |
| `config.toml`, `config.toml.bak-*` | settings; the backups are tightened like the rest |

Scrollback is terminal output and can hold anything a program printed,
secrets included. `state.redb` is not encrypted yet; owner-only modes
keep other users of the machine out, not the owner's own processes.

## Sockets

`plyd` listens on `run/sock`, `0600` inside a `0700` directory, and also
checks every connection's peer uid (`getpeereid` / `SO_PEERCRED`), closing
any that is not its own user. Whoever can connect can drive every shell.

## Logs

`ply` and `plyd` log to stderr, which is `/dev/null` for the app and the
daemon unless `ply -f` runs it in a terminal. Logs carry ids, counts,
paths and errors, never pane text, keystrokes or command lines. The one
exception is opt-in debugging: `PLY_DUMP_PTY=1` logs every byte a pane
prints.

## What leaves plyterm

| What | Where to | When | Carries | User asked? |
| --- | --- | --- | --- | --- |
| Shell and `ply run` processes | child processes on a PTY | a pane opens | the daemon's environment (what launched the first `ply`) minus version-manager variables, plus `TERM`, `COLORTERM`, `PLY=1`, `TERM_PROGRAM`, `KITTY_WINDOW_ID`, `ZDOTDIR`; `ply run` adds only the caller's `PATH` | yes |
| AI sidecar → Ollama | `http://localhost:11434` (plain HTTP, loopback) | each question | the question, the conversation so far, and, when context is on, the pane's last 40 lines and the key bindings | yes (`⌘i`) |
| AI sidecar → Anthropic / OpenAI / a custom gateway | `https://api.anthropic.com`, `https://api.openai.com/v1`, or the configured URL | each question, only with that provider configured | same as above; the API key from config or env | yes |
| AI sidecar → GitHub Copilot | `https://api.github.com/copilot_internal/v2/token`, `https://api.githubcopilot.com` | first question, then each question | the token from `gh auth token` (kept in memory), then as above | yes |
| `gh auth token` | child process | Copilot provider only | nothing in; reads the token out | yes |
| `ollama serve` | child process | the Ollama provider isn't answering | `--config` path only | yes |
| Clipboard (copy) | system pasteboard | a selection is yanked or copied | the selected text | yes |
| Clipboard (OSC 52 set) | system pasteboard | a program in a pane asks | what the program sent | the program did; on by default, like other terminals |
| Clipboard (OSC 52 read) | to the program in the pane, which may be a remote host over ssh | a program asks | the whole pasteboard, without asking | **on by default** (neovim pastes over ssh this way); `[clipboard] osc52_read = false` answers with an empty clipboard |
| URLs | `open` / `xdg-open` | a link is ⌘-clicked | the URL | yes |
| A new window | `open -na Plyterm.app` | `ply`, `ply attach`, `ply run` with no window open | session name | yes |
| `$EDITOR`, the diff viewer | typed into a pane at a prompt | the finder or AI opens a file | the path | yes |
| Files outside `~/.ply` | none at run time; `scripts/install.sh` writes `~/.local/bin/` and `/Applications/Plyterm.app` | install | the binaries | yes |

All HTTPS goes through reqwest with rustls and the bundled webpki roots;
certificate checks are on and nothing turns them off. reqwest honours
`HTTPS_PROXY` / `HTTP_PROXY` / `NO_PROXY` from the environment. There is
no telemetry, crash upload or update check.

## Repository

The whole history (`git log -p --all`) was pattern-scanned for AWS,
GitHub, Anthropic, OpenAI, Slack and Google keys, JWTs, private key
blocks and `key/secret/token/password = "…"` assignments: no hits. No
database, key or `.env` file has ever been committed; `.gitignore`
covers `target/`, `dist/`, `*.redb`, `*.db` and `.env*`.
