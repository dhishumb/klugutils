# Changelog

All notable changes to pyre will be documented here. Format adapted from
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); pyre follows
[semantic versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.1] — 2026-05-22

Patch release: app icon support in the OS chrome + an opt-out for the
`TERM_PROGRAM=ghostty` masquerade.

### Added

- **Window icon** baked into the GUI binary (`include_bytes!` of the
  256×256 PNG) so the macOS title-bar and Linux/Windows taskbars all
  show the pyre flame.
- **macOS `.app` bundle support** — new `scripts/macapp.sh` builds
  `dist/Pyre.app` (or `--install` drops it in `/Applications`). The
  bundle is a 6 KiB shim around the installed binary so Dock /
  Launchpad / ⌘-Tab pick up the proper icon via
  `Contents/Resources/pyre.icns` + `Info.plist`.
- **Generated `assets/pyre.icns`** — multi-size iconset produced from
  the SVG via `rsvg-convert` + `iconutil`. Shipped in release tarballs
  so end users can build the .app without a working svg toolchain.
- **`PYRE_TERM_PROGRAM` env knob** (read by `pyred` on shell spawn).
  Defaults to `"ghostty"` so image-preview detection keeps working;
  setting it to `"pyre"` (or anything non-ghostty) drops the
  Kitty hint env vars too. Lets users opt out when a shell's
  Ghostty-integration script gets in the way.
- **`--version` / `-V`** on every binary (`pyre`, `pyred`, `pyre-ai`).
  Release script smoke-tests them before tarballing.

### Changed

- `scripts/install.sh` runs `scripts/macapp.sh --install` on macOS by
  default — both fresh installs and `--upgrade` refreshes. Skip with
  `PYRE_SKIP_MACAPP=1`.
- `scripts/release.sh` bundles `assets/pyre.icns` + `scripts/macapp.sh`
  into the tarball alongside the existing payload.

### Fixed

- Resize chord arrow mapping was inverted relative to the divider
  naming convention. `⌘⇧← / →` now resizes side-by-side splits
  (`|`); `⌘⇧↑ / ↓` resizes stacked splits (`—`).
- Split-creation chord aligned with the help text + Ghostty
  convention: `⌘d` / `⌘i` create side-by-side; `⌘⇧d` / `⌘⇧i`
  create stacked.
- `⌘⇧Q` chord (clear-all-sessions) moved to `⌘⇧X` to dodge the
  macOS Log-Out global shortcut.

[0.1.1]: https://github.com/dhishumb/pyre/releases/tag/v0.1.1

## [0.1.0] — 2026-05-19

Initial public release. Everything below is the surface area pyre ships
with — the project has been iterated in private up to this point.

### Added — runtime

- **GPU rendering pipeline** (wgpu + glyphon, Bgra8UnormSrgb surface,
  cosmic-text Advanced shaping). Per-row buffer cache; rayon-parallel
  reshape with a thread-local FontSystem per worker. p95 ~60 ms on a
  76×302 maximised grid.
- **Multiplexer** — sessions, splits (horizontal / vertical), panes,
  named pane labels, named sessions, focus navigation (`⌘h/j/k/l`),
  resize chords (`⌘⇧← → ↑ ↓`). Sessions persist across daemon /
  client restarts via redb.
- **Vim-flavoured copy mode** — `⌘⇧K` to enter; `hjkl`/arrows,
  `v`/`Ctrl+v` visual modes, `y` yank, `d`/`t` selection-aware
  actions (delta diff staging / gtrash).
- **Finders** — `⌘p` file picker (built-in walker or `fd`),
  `⌘f` ripgrep with inline fuzzy refine, `⌘o` session picker,
  `⌘⇧p` command palette.
- **OSC 52 clipboard bridging** so nested apps that emit clipboard
  writes (neovim, tmux configs) land in the system clipboard.
- **Theme**: Dracula bg / Tokyo-Night ANSI / orange ember accent,
  reverse-video block cursor, configurable opacity.

### Added — Kitty graphics

- **APC pre-filter** (`pyre-term`) that captures `\e_G…\e\\` payloads
  vte 0.13 would otherwise drop.
- **Phases 1–5**: decode pipeline (PNG / JPEG / RGB / RGBA + base64
  off-thread on a rayon worker), textured-quad render pipeline with
  alpha-blending and per-image bind groups, `r=` / `c=` cell sizing,
  `z=` ordering, `X=` / `Y=` sub-cell offsets, `a=p` place-by-id,
  `a=d` delete (`d=I`/`d=A`), `a=q` query → OK response, per-cell
  coverage so glyphs and bg rects don't overdraw images, 256 MiB
  LRU eviction.
- **XTVERSION** (`CSI > q`) response identifying as `ghostty
  <version>` so ratatui-image / yazi / kitten-style probes detect
  Kitty graphics. `TERM_PROGRAM=ghostty` + `KITTY_WINDOW_ID=pyre`
  set on every shell spawn.

### Added — AI sidecar (`pyre-ai`)

- New crate / binary that runs as a pane command.
- **Providers**: Ollama (default; model auto-picked from
  `/api/tags`), Anthropic (`/v1/messages` SSE), OpenAI-compatible
  (`/chat/completions` SSE).
- **`⌘i` toggle** — first press opens a sidecar (right split), second
  press closes it. `⌘⇧i` opens it below.
- **Selection-as-context** — a copy-mode selection rides into the
  sidecar via `PYRE_AI_SEED`; the REPL prints it as captured
  context and combines it with the user's first prompt.
- **Per-pyre-session history** at
  `~/.pyre/ai_history/<session>.jsonl`. Resumes on reopen.
- **Slash commands**: `/models [name]`, `/reset`, `/q` · `/quit`
  · `/exit`, `/help`.
- **Pyre-aware default system prompt** so questions like "what
  does ⌘i do?" get pyre-specific answers.

### Added — daemon

- **Persistent state** under `~/.pyre/state.redb` (layouts + replay
  ring buffers).
- **Protocol** (`postcard`) covers attach / split (with custom
  `cmd` + `env` for AI panes) / resize / rename / delete / clear-all.
- **`⌘⇧X`** chord wipes every session on the daemon and re-creates
  a fresh one under the attached name in a single round trip.

### Added — tooling

- `scripts/install.sh` — installs `pyre`, `pyred`, `pyre-ai` into
  `~/.local/bin` (or `$PREFIX/bin`) and seeds `~/.pyre/`.
- `scripts/release.sh` — builds the workspace, stages a per-host-triple
  tarball, generates a SHA-256, optional `gh release upload`.

### Known limitations

- macOS launch occasionally hides the window through the maximize
  animation — by design (`with_visible(false)` + show-on-stable-size).
- No mouse-drag resize for split dividers yet — keyboard only.
- Multiplexer detection by some image-preview tools may still refuse
  inline graphics inside tmux/zellij when nested.

[0.1.0]: https://github.com/dhishumb/pyre/releases/tag/v0.1.0
