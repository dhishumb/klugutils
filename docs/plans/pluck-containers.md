# Pluck: Containers source (Podman and Docker)

## Goal

A fifth launcher entry (asked for by the user 2026-10-28): see the
running containers from Podman or Docker, and open a shell inside one
in a terminal window, "like ssh". The user narrowed it the same day:
"just list the running ones", "with a flag to see all", "and yes exec
into the vm of running ones". So the list shows running containers by
default, a toggle shows stopped ones too, images are not listed, and a
running Podman machine gets an ssh row. The entry exists only when
Podman or Docker is installed (the user's condition). Builds on 3.5.0
(Notes, Tatami); version becomes 3.6.0.

## Facts measured on the user's machine (2026-10-28)

- Podman 6.1.4 at `/opt/homebrew/bin/podman`, machine
  `podman-machine-default` (applehv) running; its connections are
  `ssh://` to the VM, rootless default plus a root one.
- Docker 29.8 CLI at `/Applications/Docker.app/Contents/Resources/bin/docker`;
  Docker Desktop not running (socket missing). Docker has a context
  named `podman` pointing at the Podman socket, so the same containers
  can show up through both CLIs.
- `podman ps -a --format json`: ~0.2 s. `podman images --format json`:
  ~0.7 s. Both must run off the UI thread.
- Never-exited containers report `ExitedAt: -62135596800` and a status
  of `Exited (0) 292 years ago`.
- Terminals installed: Plyterm (the user's own, `~/.local/bin/ply`:
  `ply attach <name>` opens a window on a named session, `ply send
  <name> <text>` types into it, `ply ls`, `ply delete <name>`),
  Ghostty, kitty, and Terminal.app.

## Design

### Shape

```
┌────────────────────────────────────────────────────────────────┐
│ Search Containers                                               │
│ ▸ searxng           searxng/searxng:latest     Up 16 hours     │
│   podman machine    podman-machine-default     running         │
│ Enter shell  Ctrl+l logs  Ctrl+s stop  ← back  Esc              │
└────────────────────────────────────────────────────────────────┘
```

### Decisions

1. **Engines.** `src/sources/containers.rs`. At startup find `podman`
   (PATH, `/opt/homebrew/bin`, `/usr/local/bin`, `/opt/podman/bin`) and
   `docker` (PATH, `/usr/local/bin`,
   `/Applications/Docker.app/Contents/Resources/bin`, `~/.docker/bin`).
   The source is in the root only when at least one was found. Rows from
   every found engine; when both are present each hint names the engine,
   and a container or image already listed by Podman (same full id) is
   skipped from Docker. An engine that fails (daemon or machine down)
   contributes no rows and the footer says `podman is not running` (or
   the first stderr line); Docker failing while Podman works stays
   quiet in the footer and is logged once per open.

2. **Flat, running containers by default; `Ctrl+a` shows all.** No tab
   strip. Rows come from `<engine> ps --format json`, so only running
   containers are listed, newest started first. `Ctrl+a` flips a
   show-all flag: the worker then runs `ps -a`, stopped containers follow
   the running ones (by created time descending) with the status
   `Exited 18 h ago` (no age when `ExitedAt` is not a real time:
   never-run containers report `-62135596800`), and the search hint reads
   `Search Containers (all)`. The flag is saved as config
   `containers_show_all` (default `false`) so it sticks across opens and
   restarts, and appears as a checkbox in Settings. Text: the container name. Hint (dim):
   the image shortened (drop the registry host and any `@sha256:`
   digest, keep `repo:tag`; a bare digest shows the first 12 hex
   characters), then the status (`Up 16 hours`), then the engine when
   both exist. A running Podman machine appears last as `podman
   machine` with its name (`podman machine list --format json`, running
   ones only). Query matches name, image, id prefix. When nothing runs,
   one dim line says `no running containers`.

3. **Refresh off the UI thread.** A worker thread runs the listing on
   entry and then every 2 s while the source is open and sends the
   parsed rows over a channel; the panel never blocks on a CLI.
   Selection is kept on the same id across refreshes. Until the first
   result arrives the list shows a single dim `loading…` line. Stop the
   worker's loop when the source closes.

4. **Keys.**
   - Container: `Enter` opens a shell in a terminal:
     `<engine> exec -it <name> sh -c 'command -v bash >/dev/null && exec bash || exec sh'`.
   - `Ctrl+l` opens `<engine> logs -f --tail 200 <name>` in a terminal.
   - `Ctrl+s` stops a running container (stays open, footer shows
     `stopped searxng` for 2 s; the row leaves on the next refresh unless
     show-all is on). With show-all on, `Enter` or `Ctrl+s` on a stopped
     container starts it (footer `started cfaas-postgres`); a second
     `Enter` once it runs opens the shell.
   - `Ctrl+a` toggles show-all (any row, footer `showing all` /
     `showing running` for 2 s).
   - Podman machine row: `Enter` opens `podman machine ssh <name>` in a
     terminal (that is literally ssh into the VM). No stop key on it.
   Commands that open a terminal hide the panel first without handing
   focus back to the previous app. `Ctrl+s` runs on the worker thread
   and triggers a refresh. Footer hints spell keys out and change with
   the highlighted row's kind.

5. **Terminal launching is its own module.** `src/terminal.rs`:
   `open(title: &str, argv: &[String]) -> Result<(), String>`, used only
   by this source for now. Config `terminal`: `auto` (default),
   `plyterm`, `ghostty`, `kitty`, `terminal`. `auto` picks the first
   installed in that order. Recipes:
   - Plyterm: session `pluck-<slug of title>`; spawn `ply attach
     <session>` detached; poll `ply ls` every 100 ms for up to 3 s until
     the session is listed; then `ply send <session> "exec <quoted
     argv>"`, so leaving the container ends the pane. If the session
     already existed before attach, delete it first (`ply delete`) so
     the command never types into a running shell.
   - Ghostty: `open -na Ghostty --args -e <argv…>`.
   - kitty: `open -na kitty --args <argv…>`.
   - Terminal.app: `osascript` `tell application "Terminal" to do script
     "<quoted argv>"` then `activate`.
   Arguments are POSIX shell-quoted where a shell sees them (unit tested
   with spaces, quotes and `$`). Failures go to the footer and the log.
   The builder verifies the Plyterm recipe by hand first and adapts it if
   `ply` behaves differently (for example if `attach` blocks or `send`
   needs the pane ready); note any change in DEVELOPER.md.

6. **Registry order.** Clipboard, Notes, Processes, Tatami, Containers,
   then Menu. No hotkey by default; add `containers_hotkey`, default
   empty (disabled), like `tatami_hotkey`.

7. **Out of scope.** Remote engines over `podman system connection` /
   Docker contexts other than the default, pods, compose projects,
   volumes, images, removing containers,
   image pulls, Windows support (the source is macOS-only like
   Tatami).

## Files

- `src/sources/containers.rs` (new): engine discovery, JSON parsing,
  rows, worker, actions. `src/terminal.rs` (new).
- `src/sources/mod.rs`: id, actions, registry. `src/app.rs`: worker
  channel, per-kind keys and footers,
  `loading…` row, log name `containers`.
- `src/config.rs`, `src/settings.rs`: `terminal`, `containers_hotkey`,
  `containers_show_all`.
- Docs: README, USER_GUIDE ("Containers"), DEVELOPER (modules,
  decisions, the terminal recipes), CHANGELOG 3.6.0, Cargo.toml 3.6.0.

## Tests that must pass

- `cargo test --release`, all existing tests, plus:
  - `sources::containers::tests` on fixtures copied from real `podman
    ps --format json`, `podman machine list --format json` and `docker
    ps --format '{{json .}}'` output: sort order, image shortening
    (registry, digest), Docker rows with a Podman id are skipped, a
    stopped machine is not listed, show-all off lists only running
    containers and on lists stopped ones after them with the right
    status (the `292 years` case shows no age), the action for a stopped
    row is start, query hits, the action for each row
    kind, the empty-list line.
  - `terminal::tests`: shell quoting; `auto` order given a fake set of
    installed terminals; the Plyterm session slug.
  - Registry: Containers absent when no engine binary is found.
  - `config::tests`: `terminal` defaults to `auto`;
    `containers_show_all` defaults to `false`; `containers_hotkey`
    missing or blank stays disabled.
- `cargo build --release` with no warnings.

## Measurement

- Opening Containers shows `loading…` and then rows; the panel's frame
  time never stalls on the CLI (no `panel shown` delay compared with
  Processes).
- The rows match `podman ps` exactly; no stopped container appears.
  `Ctrl+a`: the rows match `podman ps -a`; close and reopen, still all;
  `Ctrl+a` again goes back to running only.
- `Enter` on `searxng` opens a Plyterm window inside the container;
  `exit` closes that pane.
- `Ctrl+l` follows its logs in a terminal.
- `Enter` on the podman machine row gives a shell in the VM.
- `Ctrl+s` on a throwaway container (`podman run -d --name pluck-test
  alpine sleep 600`) stops it and it leaves the list; clean it up after.
- With no engine binary found (unit-level), the entry is not in the root.
