# Rules layer (the `rules` document + `<repo>/.kludge/rules.toml`)

Status: **live**. Loader, native lint, and integration with the
coder loop (system-prompt injection on every planner / coder /
reviewer dispatch) all ship today. This guide is the schema reference
and the chat-command rundown.

## Where they live

| Path                                  | Purpose                                                |
| ------------------------------------- | ------------------------------------------------------ |
| the `rules` config document           | Your defaults across every project (user-level). `kludge config edit rules`; was `~/.kludge/rules.toml` before v3.8 (imported once on upgrade). |
| `<repo>/.kludge/rules.toml`           | Per-project rules — **checked into the repo**.         |

Loaded together; **project wins** on conflicting keys. List entries
are concatenated and de-duplicated (case-sensitive). Project lints are
appended after user lints. Both are optional. `$KLUDGE_RULES_PATH`
names an override file read instead of the `rules` document (tests and
isolated daemons); the project file is found by walking up from the
session's cwd looking for `.kludge/rules.toml`.

`!rules` lists the active merged ruleset; `!rules reload` re-merges
the `rules` document with the project file. `!reload` does so
implicitly.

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
  "No mocks for the database; integration tests hit a real SQLite table.",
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

## Sample files

Formerly `examples/rules/`. The user sample is the shape of the `rules`
config document (`kludge config edit rules`); the project sample goes
in `<repo>/.kludge/rules.toml`, which stays a file checked into the
repo.

### User rules (the `rules` document)

```toml
# User-level rules — the `rules` document (kludge config import rules <file>).
#
# Apply across every project you launch kludge from. Project-level
# rules (in <repo>/.kludge/rules.toml) merge on top and win on
# conflicts. List entries from both files concat + de-dupe.

# -------------------------------------------------------------------- #
# Free-form text rules                                                 #
# -------------------------------------------------------------------- #
# Concatenated into the system prompt sent to every coder / planner /
# reviewer dispatch. Section names under [code.*] and [agent_use] are
# convention; the loader flattens all of them.

[code.style]
rules = [
  "Prefer Result<T, E> over panicking. .unwrap() / .expect() are fine in tests only.",
  "Iterators over manual index loops where readable.",
  "Line length: 100. Wrap function signatures across lines past that.",
  "No trailing whitespace. End every file with a single newline.",
]

[code.patterns]
rules = [
  "Reuse existing helpers before introducing new abstractions.",
  "Avoid premature abstraction — three similar lines beats a one-call helper.",
  "Public functions get a one-line doc comment about WHY, not WHAT.",
]

[code.tests]
rules = [
  "Tests live next to the code they cover (#[cfg(test)] mod tests in Rust).",
  "Cover the WHY-non-obvious case, not coverage-for-coverage's-sake.",
]

[agent_use]
rules = [
  "Use the long-context agent for design discussion / multi-file refactors.",
  "Use the surgical edit agent for focused single-file changes.",
  "Use a local model for boilerplate / pure transformations.",
]

# -------------------------------------------------------------------- #
# Machine-checkable lints (regex)                                      #
# -------------------------------------------------------------------- #
# Run after each generated diff is applied. Advisory only — the !agent
# loop never auto-aborts. Findings render in the transcript with color
# by severity (info=dim, warn=yellow, block=red).

[[lints]]
name      = "no-unwrap"
deny      = '\.unwrap\('
paths     = ["src/**/*.rs"]
exclude   = ["**/tests/**", "**/*_test.rs", "**/test_*.rs"]
severity  = "warn"
message   = "Don't unwrap in production code; propagate the error."

[[lints]]
name      = "no-todo-in-commit"
deny      = '\bTODO\b'
paths     = ["**/*.rs", "**/*.ts", "**/*.tsx", "**/*.py", "**/*.go"]
severity  = "info"
message   = "Resolve TODOs before merging or convert to a tracked issue."

[[lints]]
name      = "no-console-log"
deny      = 'console\.log\('
paths     = ["**/*.ts", "**/*.tsx", "**/*.js"]
exclude   = ["**/tests/**", "**/scripts/**"]
severity  = "warn"
message   = "Use a real logger; console.log slips into prod bundles."
```

### Project rules (`<repo>/.kludge/rules.toml`)

```toml
# Project-level rules — copy into <repo>/.kludge/rules.toml.
#
# Checked into the repo so every contributor (and every kludge agent
# invocation) sees them. Merged on top of the `rules` document: project
# wins on conflicts, list entries from both files concat + de-dupe.
#
# This sample is shaped for a Rust / TUI codebase, but works as a
# starting point for anything.

# -------------------------------------------------------------------- #
# Free-form text rules                                                 #
# -------------------------------------------------------------------- #

[code.style]
rules = [
  "Avoid Ctrl-* shortcuts (project runs inside a terminal multiplexer).",
  "No new external dependencies without flagging in the PR description.",
  "Render loop never blocks on I/O; long work goes on the runtime via mpsc.",
]

[code.patterns]
rules = [
  "One module per tab under src/tabs/<name>/.",
  "All new chat commands get a row in !help and the relevant guides.",
  "Persistence tables in the store are namespaced by tab: http/collections, http/history, etc.",
]

[code.tests]
rules = [
  "Tests live next to the code they cover (#[cfg(test)] mod tests).",
  "UI changes need to be exercised in a real terminal — type-check passes don't catch layout regressions.",
]

[agent_use]
rules = [
  "Prefer the long-context planner for cross-file refactors.",
  "Prefer the focused-edit agent for single-file changes.",
]

# -------------------------------------------------------------------- #
# Machine-checkable lints (regex)                                      #
# -------------------------------------------------------------------- #

[[lints]]
name     = "no-ctrl-keybind"
deny     = 'KeyCode::Char\([\x27"][a-z][\x27"]\).*KeyModifiers::CONTROL'
paths    = ["src/**/*.rs"]
severity = "warn"
message  = "Avoid Ctrl-* keybinds; they collide with terminal multiplexers."

[[lints]]
name     = "no-blocking-io-in-render"
deny     = '(std::fs::|std::io::stdin|std::process::Command::new\(.*\)\.output)'
paths    = ["src/tabs/**/*.rs"]
exclude  = ["**/tests/**"]
severity = "warn"
message  = "Long I/O in tab render path — push it onto the runtime instead."

[[lints]]
name     = "doc-pub-fn"
require  = '^pub fn .+\)\s*->\s*[^{]+\s*\{'
preceding = '^\s*(///|//!)'
paths    = ["src/**/*.rs"]
severity = "info"
message  = "Public functions get a one-line doc comment (why, not what)."
```
