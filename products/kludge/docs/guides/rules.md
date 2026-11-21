# Rules layer (the `rules` document + `<repo>/.kludge/rules.toml`)

Rules tell the coding agents how your code should look, and lints check
what they write. The `!agent` loop, `!apply` and `!lint` use them. This
guide is the schema and the chat commands.

## Where they live

| Where | Purpose |
| --- | --- |
| the `rules` config document | Your defaults across every project. `kludge config edit rules` |
| `<repo>/.kludge/rules.toml` | Per-project rules, a file **checked into the repo** |

Both are optional and loaded together; **project wins** on conflicting
keys. List entries are concatenated and de-duplicated (case-sensitive),
and project lints follow user lints. The project file is found by walking
up from the session's directory. An invalid file is a warning and that
file is skipped; a bad regex skips only that lint.

## See and reload the rules

You changed a rules file and want it live. In the chat, `!rules` lists the
active merged ruleset and `!rules reload` re-reads both files first;
`!reload` does too. `!lint <path>` runs the lints over one file, handy for
trying a new lint without the coder loop.

## Free-form rules

You want the agent to follow guidance. Write it as text under `[code.<name>]`
or `[agent_use]`; every entry is added to the system prompt of every
planner, coder and reviewer call.

```toml
[code.style]
rules = [
  "Use Result<T, E> over panics. .unwrap() is fine in tests only.",
  "Line length: 100.",
]

[code.tests]
rules = ["Every change to src/ adds or updates a test in the same module."]

[agent_use]
rules = ["Use claude for design discussion, aider for single-file edits."]
```

Only `[code.<name>]` tables (any name), `[agent_use]` and `[[lints]]` are
read; any other top-level table is ignored.

## Machine-checkable lints

You want a mistake caught automatically. Add a `[[lints]]` table:

```toml
[[lints]]
name      = "no-unwrap"
deny      = '\.unwrap\('                  # a regex that must NOT match
paths     = ["src/**/*.rs"]
exclude   = ["**/tests/**", "**/*_test.rs"]
severity  = "warn"                        # info | warn | block
message   = "Don't unwrap in production code; propagate the error."

[[lints]]
name      = "doc-pub-fn"
require   = '^pub fn .+\)\s*->\s*[^{]+\s*\{'   # lines to look at
preceding = '^\s*(///|//!)'                      # what must be above them
paths     = ["src/**/*.rs"]
severity  = "info"
message   = "Public functions need a one-line doc comment."
```

| Setting | Effect |
| --- | --- |
| `name` | Shown with each finding |
| `deny` | Fires on each line that matches |
| `require` | With `preceding`: fires on each line that matches `require` whose previous line does not match `preceding`. Without `preceding` it never fires |
| `ast` | A built-in AST check (below); use instead of `deny` / `require` |
| `paths` | Globs of files to check; empty = all |
| `exclude` | Globs to skip |
| `severity` | `info`, `warn` (the default) or `block`; `warning` and `error` are accepted |
| `message` | Shown with the finding |

A TOML literal string (single quotes) cannot hold a single quote: write
`\x27` in the regex.

### AST-based lints (Rust)

`ast = "..."` replaces the per-line check with a syntax-tree walk that
skips `#[cfg(test)]` modules and `#[test]` functions.

| Identifier | What it flags |
| --- | --- |
| `rust/unwrap-call` | `.unwrap()` and `.expect()` outside test code |
| `rust/panic-macro` | `panic!`, `unimplemented!`, `todo!`, `unreachable!` outside test code |

```toml
[[lints]]
name     = "no-unwrap-in-prod"
ast      = "rust/unwrap-call"
paths    = ["**/*.rs"]
severity = "warn"
message  = "Use `?` or `unwrap_or` instead of `.unwrap()` in production code."
```

## Severity

All severities are advisory: the loop never aborts on a finding, and you
re-prompt if you want it fixed. `info` and `warn` print as system lines;
`block` prints as an error line.

## Sample files

Two starting points. The user sample is the shape of the `rules`
document (`kludge config edit rules`); the project sample goes in
`<repo>/.kludge/rules.toml`, a file checked into the repo.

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
# loop never auto-aborts. A block finding shows as an error line.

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
