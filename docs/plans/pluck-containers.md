# Pluck: Containers source (Podman and Docker)

## Goal

A fifth launcher entry (asked for by the user 2026-10-28): see
containers and images from Podman or Docker, and open a shell inside a
container in a terminal window, "like ssh". The entry exists only when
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
│ Search Containers                       CONTAINERS · IMAGES     │
│ ▸ searxng           searxng/searxng:latest     Up 16 hours  ●  │
│   cfaas-postgres    library/postgres           Exited 18 h ago │
│   podman machine    podman-machine-default     running         │
│ Enter shell  Ctrl+s start/stop  Ctrl+l logs  Ctrl+Backspace remove  ← back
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

2. **Two sections: `CONTAINERS · IMAGES`.** The strip shows as it does
   for the clipboard. Containers: running first, then by created time
   descending. Text: the container name. Hint (dim): the image shortened
   (drop the registry host and any `@sha256:` digest, keep `repo:tag`;
   a bare digest shows the first 12 hex characters), then `Up 16 hours`
   or `Exited 18 h ago` (no age when `ExitedAt` is not a real time),
   then the engine when both exist. Podman machines appear at the end
   of CONTAINERS as `podman machine` with the machine name and
   `running` or `stopped` (`podman machine list --format json`). Images:
   newest first. Text: `repo:tag`, or `<none>` plus the short id. Hint:
   short id, size (`264 MB`, `1.2 GB`), age, `in use` when a container
   uses it. Query matches name, image, id prefix, state.

3. **Refresh off the UI thread.** A worker thread runs the listings on
   entry and then every 2 s for containers and every 10 s for images
   while the source is open (images also on switching to the IMAGES
   section), and sends the parsed rows over a channel; the panel never
   blocks on a CLI. Selection is kept on the same id across refreshes.
   Until the first result arrives the list shows a single dim
   `loading…` line. Stop the worker's loop when the source closes.

4. **Keys.**
   - Container, running: `Enter` opens a shell in a terminal:
     `<engine> exec -it <name> sh -c 'command -v bash >/dev/null && exec bash || exec sh'`.
   - Container, stopped: `Enter` starts it and stays open; the footer
     shows `started cfaas-postgres` for 2 s; a second `Enter` once it
     runs opens the shell.
   - `Ctrl+s` starts or stops (stays open, footer reports).
   - `Ctrl+l` opens `<engine> logs -f --tail 200 <name>` in a terminal.
   - `Ctrl+Backspace` removes a stopped container (`rm`); a running one
     is refused with `stop it first`.
   - Podman machine row: `Enter` opens `podman machine ssh <name>` in a
     terminal (that is literally ssh into the VM); `Ctrl+s` starts or
     stops the machine.
   - Image: `Enter` opens `<engine> run --rm -it <image> sh -c '…same
     bash-or-sh…'` in a terminal; `Ctrl+Backspace` removes the image
     (`rmi`, no force); the engine's error, such as image in use, goes
     to the footer.
   Commands that open a terminal hide the panel first without handing
   focus back to the previous app. Stay-open commands run on the worker
   thread and trigger a refresh. Footer hints spell keys out and change
   with the highlighted row's kind.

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
   volumes, image pulls, Windows support (the source is macOS-only like
   Tatami).

## Files

- `src/sources/containers.rs` (new): engine discovery, JSON parsing,
  rows, worker, actions. `src/terminal.rs` (new).
- `src/sources/mod.rs`: id, actions, registry. `src/app.rs`: section
  strip for the source, worker channel, per-kind keys and footers,
  `loading…` row, log name `containers`.
- `src/config.rs`, `src/settings.rs`: `terminal`, `containers_hotkey`.
- Docs: README, USER_GUIDE ("Containers"), DEVELOPER (modules,
  decisions, the terminal recipes), CHANGELOG 3.6.0, Cargo.toml 3.6.0.

## Tests that must pass

- `cargo test --release`, all existing tests, plus:
  - `sources::containers::tests` on fixtures copied from real `podman
    ps -a --format json`, `podman images --format json`, `podman machine
    list --format json` and `docker ps -a --format '{{json .}}'` output:
    sort order, image shortening (registry, digest, `<none>`), size and
    age formatting, the `292 years` case shows no age, Docker rows with
    a Podman id are skipped, query hits, the action for each row kind
    and state.
  - `terminal::tests`: shell quoting; `auto` order given a fake set of
    installed terminals; the Plyterm session slug.
  - Registry: Containers absent when no engine binary is found.
  - `config::tests`: `terminal` defaults to `auto`; `containers_hotkey`
    missing or blank stays disabled.
- `cargo build --release` with no warnings.

## Measurement

- Opening Containers shows `loading…` and then rows; the panel's frame
  time never stalls on the CLI (no `panel shown` delay compared with
  Processes).
- `Enter` on `searxng` (running) opens a Plyterm window inside the
  container; `exit` closes that pane.
- `Enter` on a stopped container starts it (`podman ps` shows it up),
  then a second `Enter` opens the shell. `Ctrl+s` stops it again.
- `Enter` on the podman machine row gives a shell in the VM.
- Images list shows 31 images matching `podman images`; `Enter` on one
  opens a throwaway shell and `podman ps -a` shows nothing left after
  `exit`.
- With `PATH` stripped and the engine paths absent (unit-level), the
  entry is not in the root.
