# Rules layer (`~/.kludge/rules.toml` + `<repo>/.kludge/rules.toml`)

Status: **live**. Loader, native lint, and integration with the
coder loop (system-prompt injection on every planner / coder /
reviewer dispatch) all ship today. This guide is the schema reference
and the chat-command rundown.

## Where they live

| Path                                  | Purpose                                                |
| ------------------------------------- | ------------------------------------------------------ |
| `~/.kludge/rules.toml`                | Your defaults across every project (user-level).       |
| `<repo>/.kludge/rules.toml`           | Per-project rules — **checked into the repo**.         |

Loaded together; **project wins** on conflicting keys. List entries
are concatenated and de-duplicated (case-sensitive). Project lints are
appended after user lints. Both files are optional. The user file path
honours `$KLUDGE_RULES_PATH`; the project file is found by walking up
from cwd looking for `.kludge/rules.toml`.

`!rules` lists the active merged ruleset; `!rules reload` re-reads
both files. `!reload` does so implicitly.

`!lint <path>` runs the loaded native lints over a single file in the
worktree — handy for trying out a new lint without invoking the
coder loop.

## Schema

Two kinds of rules: free-form text and machine-checkable lints.

### Free-form rules

Concatenated into the system prompt sent to every coder / planner /
reviewer call. Use these for guidance the agent should *internalise*
before generating:

```toml
[code.style]
rules = [
  "Use Result<T, E> over panics. .unwrap() is fine in tests only.",
  "Prefer iterators over manual loops where readable.",
  "Line length: 100. Wrap function signatures across lines past that.",
]

[code.patterns]
rules = [
  "Use existing helpers in src/agents/ before adding new ones.",
  "All new public fns get a one-line doc comment about WHY, not WHAT.",
]

[code.tests]
rules = [
  "Every change to src/ adds or updates a test in the same module.",
  "No mocks for the database; integration tests hit a real LanceDB table.",
]

[agent_use]
rules = [
  "Use claude for design discussion / multi-file refactors.",
  "Use aider for focused single-file edits.",
  "Use ollama-local for boilerplate / pure transformations.",
]
```

Sections are arbitrary — `[code.style]`, `[code.patterns]`, etc. are
just convention. Anything under `[code.*]` and `[agent_use]` gets
flattened into the system prompt at run time.

### Machine-checkable lints

Regex-based rules fired by the native kludge lint over generated
diffs. Each lint is one `[[lints]]` table:

```toml
[[lints]]
name      = "no-unwrap"
deny      = '\.unwrap\('                  # regex pattern (must NOT match)
paths     = ["src/**/*.rs"]
exclude   = ["**/tests/**", "**/*_test.rs", "**/test_*.rs"]
severity  = "warn"                        # info | warn | block
message   = "Don't unwrap in production code; propagate the error."

[[lints]]
name      = "doc-pub-fn"
require   = '^pub fn .+\)\s*->\s*[^{]+\s*\{'   # heuristic: pub fn line
preceding = '^\s*(///|//!)'                    # must have a doc above
paths     = ["src/**/*.rs"]
severity  = "info"
message   = "Public functions need a one-line doc comment."

[[lints]]
name      = "no-todo-in-commit"
deny      = '\bTODO\b'
paths     = ["**/*.rs", "**/*.ts"]
severity  = "warn"
message   = "Resolve TODOs before merging or convert to a tracked issue."
```

| Field      | Type      | Effect                                                |
| ---------- | --------- | ----------------------------------------------------- |
| `name`     | string    | Identifier shown in the finding output.               |
| `deny`     | regex     | Lint fires when the pattern is present.               |
| `require`  | regex     | Lint fires when the pattern is **absent** (paired with `preceding`). |
| `preceding`| regex     | When present with `require`, the line above the matched `require` line must match this. Useful for "doc comment above pub fn" style rules. |
| `ast`      | string    | Built-in AST check identifier (see below). Mutually exclusive with `deny` / `require`. |
| `paths`    | glob list | Files to consider. Empty = all.                       |
| `exclude`  | glob list | Files to skip.                                        |
| `severity` | string    | `info` · `warn` · `block` (advisory always; severity drives display only — the loop never auto-aborts on lint findings, per design). |
| `message`  | string    | Surfaced verbatim with the finding.                   |

#### AST-based lints (Rust)

`ast = "..."` swaps the per-line regex check for a `syn`-based AST
walk. The walker tracks `#[cfg(test)]` modules and `#[test]`
functions, so production-only findings are emitted by default. Built-in
checks:

| Identifier               | What it flags                                                         |
| ------------------------ | --------------------------------------------------------------------- |
| `rust/unwrap-call`       | `.unwrap()` and `.expect()` method calls outside test scope.          |
| `rust/panic-macro`       | `panic!`, `unimplemented!`, `todo!`, `unreachable!` outside test scope. |

```toml
[[lints]]
name      = "no-unwrap-in-prod"
ast       = "rust/unwrap-call"
paths     = ["**/*.rs"]
severity  = "warn"
message   = "Use `?` or `unwrap_or` instead of `.unwrap()` in production code."
```

Tree-sitter-backed checks for non-Rust languages are queued.

### Severity

All severity levels are **advisory** — the coding-agent loop never
auto-aborts on lint findings. The user re-prompts if they want them
addressed. Severity drives how the finding is displayed:

- `info`  — dim italic, easy to skim past.
- `warn`  — yellow.
- `block` — red, plus a transcript footer that the user explicitly
  acknowledges.

## Enforcement summary

```
                        ┌───────────────────────┐
                        │  rules system prompt  │  always
                        └──────────┬────────────┘
                                   │
                                   ▼
                        ┌───────────────────────┐
                        │   coder generates     │
                        └──────────┬────────────┘
                                   │
                                   ▼
                        ┌───────────────────────┐
                        │  apply diff (y/n)     │  user gates
                        └──────────┬────────────┘
                                   │
                                   ▼
                        ┌───────────────────────┐
                        │  run test_command     │  fail → loop
                        └──────────┬────────────┘
                                   │
                                   ▼
                        ┌───────────────────────┐
                        │  native lint (regex)  │  advisory
                        └──────────┬────────────┘
                                   │
                                   ▼
                        ┌───────────────────────┐
                        │  reviewer agent pass  │  advisory
                        └───────────────────────┘
```

Tests drive the loop; everything else informs the user. See
[`docs/CODER.md`](../CODER.md) for the rationale.

## Examples for kludge itself

Here's a `.kludge/rules.toml` you could drop into the kludge repo:

```toml
[code.style]
rules = [
  "Avoid Ctrl-* shortcuts (project runs inside zellij; collisions).",
  "Use Result<T, E> over panics. .unwrap() is fine in tests only.",
]

[code.patterns]
rules = [
  "One module per tab under src/tabs/<name>/.",
  "All new chat commands get a row in !help and the relevant guides.",
  "Render loop never blocks on I/O; long work goes on the runtime via mpsc.",
]

[code.tests]
rules = [
  "Tests live next to the code they cover (#[cfg(test)] mod tests).",
  "Don't add tests just because; cover the WHY-non-obvious cases.",
]

[agent_use]
rules = [
  "Use claude for cross-file refactors and architecture review.",
  "Use aider for surgical single-file edits.",
]

[[lints]]
name     = "no-ctrl-keybind"
deny     = 'KeyCode::Char\([\'"][a-z][\'"]\).*KeyModifiers::CONTROL'
paths    = ["src/**/*.rs"]
severity = "warn"
message  = "Avoid Ctrl-* keybinds; they collide with zellij."

[[lints]]
name     = "no-unwrap"
deny     = '\.unwrap\('
paths    = ["src/**/*.rs"]
exclude  = ["**/tests/**", "**/*_test.rs"]
severity = "warn"
message  = "Don't unwrap in production code."
```
