# Git tab opens on the session's repo; rendered markdown preview

## Goal

Two daily-driver gaps. (1) Open kludge in a project folder, go to Git
without opening a file: the tab shows the first `[git] repos` entry,
not the folder you are in. (2) Markdown files show as raw text
everywhere; the user wants a rendered preview, and a way to open the
file in an external viewer (`mdx` on macOS) when installed.

## Design

### Git: default repo = the session's cwd
- On creation (and whenever the session cwd changes before a repo was
  chosen explicitly), the Git tab resolves `ctx.cwd()` upward to the
  nearest `.git` (worktrees and gitlinks included) and selects that
  repo; it is added to the dropdown as the first entry (marked `(cwd)`)
  if `[git] repos` does not list it. The configured list keeps its
  order after it. Only if the cwd is not inside a repo does the first
  configured entry win, with the status line saying `not a git repo:
  <cwd>; showing <first>`. An explicit choice from the dropdown sticks
  for the session (`repo_chosen` flag). Editor-driven repo switches
  (`OpenInEditorTab` of a file in another repo, if that exists today)
  are unchanged.
- Per session (the cwd is per session); the resolution runs in `poll`
  / on first render, never in `render`.

### Markdown: rendered preview
- **Shared renderer** `kludge_buffer::markdown::render(text, width) ->
  Vec<Line>` (no new dependency: a small block parser - ATX headings,
  paragraphs with soft-wrap, bullet / numbered lists with nesting,
  task boxes `[ ]` / `[x]`, block quotes, fenced code with syntect
  highlighting by the fence language, inline code, **bold**, *italic*,
  links shown as `text (url)`, tables as aligned columns, horizontal
  rules, images as `[image: alt]`, `[[wiki links]]` kept as the Notes
  tab draws them). ASCII only (bullets `-`, boxes `[x]`, rules `---`,
  table borders from the box-drawing set allowed by the glyph rule).
  Output is a `ViewerPane` (the read-only vim viewer: motions, `/`,
  `V y`), so copying from the rendered view works. Width-aware: re-laid
  out on resize, cached by (text revision, width).
- **Where it shows**:
  - Files tab preview: `.md` / `.markdown` / `README` render by default;
    `r` toggles raw / rendered for the focused preview.
  - Editor tab: `:preview` (and `<leader> m p`) opens the rendered
    markdown of the current buffer in a vertical split that follows the
    buffer (re-rendered on change, scroll kept near the cursor's
    heading); closes with `:q` in that pane. Read-only.
  - Notes tab: the detail pane renders (this was tier-2 backlog); `r`
    toggles raw.
- **External viewer**: `[ui] markdown_viewer = "mdx"` (empty default).
  When set, `O` in Files on a markdown file, `:preview!` in the editor
  and `O` in Notes (on the note exported to a temp `.md`) run
  `<viewer> <path>` through `ctx.child_env()` on a worker, detached;
  when unset, `O` falls back to the OS opener (`open` on macOS,
  `xdg-open` elsewhere), which is what `o` already does for any file.
  The status line says what was launched or that the viewer was not
  found on `PATH`.

## Files

`crates/kludge-tab-git/src/{lib.rs,git/repo.rs}`,
`crates/kludge-buffer/src/markdown.rs` (new) + `lib.rs`,
`crates/kludge-tab-explorer/src/lib.rs`,
`crates/kludge-tab-editor/src/lib.rs` (+ `preview.rs`),
`crates/kludge-tab-notes/src/lib.rs`, `crates/kludge-config`
(`markdown_viewer`), crate `CLAUDE.md`s, `docs/guides/{git,files,editor,
notes,config}.md`, `CHANGELOG.md`.

## Tests that must pass

1. Git: a session cwd inside fixture repo B with `[git] repos = [A]`
   opens on B with B first in the dropdown marked `(cwd)`; a cwd outside
   any repo opens on A with the status line; an explicit dropdown choice
   is kept; a cwd in a worktree / submodule resolves to that checkout.
2. Markdown renderer: fixtures for every construct above against
   expected line text; width 40 vs 120 re-wraps; fenced Rust / JSON is
   highlighted (spans carry a non-default style); ASCII-only output
   (glyph guard); a 1 MB document renders under 50 ms.
3. Files: `.md` renders, `r` toggles raw, `V j y` yanks from the
   rendered view; `O` with `markdown_viewer` set spawns the configured
   command with the path (fake viewer script records argv); unset ->
   the OS opener; missing viewer -> status line.
4. Editor: `:preview` opens the split, follows an edit, `:q` closes it;
   `:preview!` launches the viewer.
5. Notes: the detail renders; `r` raw; `O` launches on the exported
   temp file.
6. Glyph guards (`files:md-preview`, `editor:md-preview`,
   `notes:md-render`); `cargo test --workspace`; slim build.

## Measurement

Files preview of a 5k-line markdown file opens under 50 ms; the editor
preview re-render on a keystroke under 5 ms for a 500-line document
(windowed / cached by revision).

## Builder brief

Implement the Design in full in your worktree on branch
`git-cwd-md-preview`; one commit at the end with the trailer
`Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>`. Read
`CLAUDE.md`, `crates/kludge-tab-git/CLAUDE.md`,
`crates/kludge-buffer/CLAUDE.md` (the viewer rule), the explorer /
editor / notes guides, this plan. No `cargo fmt --all`, no `git stash` /
`git checkout --` / `git restore` / `git reset` in the kludge tree
(fixture repos are yours); no live binary; no Ctrl/Alt; no bare Space;
ASCII chrome; no new dependency (flag it if you believe one is
unavoidable). Gates before commit: `cargo test --workspace --no-fail-fast`
exits 0, `cargo check --no-default-features -p kludge-core --tests`.
Report: the cwd-resolution rule as implemented, one rendered-markdown
test render, the key table (Files / Editor / Notes), test counts,
measurements, deviations, unverified.
