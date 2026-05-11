# Rules samples

Two scopes:

| File                        | Where it lives                       | Loaded by                                    |
| --------------------------- | ------------------------------------ | -------------------------------------------- |
| [`rules.user.example.toml`](rules.user.example.toml) | `~/.kludge/rules.toml`               | every `!agent` run, across every project     |
| [`rules.project.example.toml`](rules.project.example.toml) | `<repo>/.kludge/rules.toml`          | only when kludge is launched from that repo  |

Both are merged at load time. **Project wins** on conflicting keys;
list entries are concatenated and de-duplicated. Lints from both files
fire in advisory mode (the loop never auto-aborts on lint findings —
the user re-prompts if they want them addressed).

## Try it

```sh
# Drop a sample into your config dir to start
cp examples/rules/rules.user.example.toml ~/.kludge/rules.toml

# Or, for a project-scoped sample, into the current repo
mkdir -p .kludge && cp examples/rules/rules.project.example.toml .kludge/rules.toml
```

In chat:

```
!rules                 # show the merged active ruleset
!rules reload          # re-read both files
!lint src/main.rs      # run native regex lints over one file
```

The free-form `[code.*]` and `[agent_use]` sections get flattened into
the system prompt sent to the planner / coder / reviewer on every
`!agent` step.

## Schema

Two kinds of rules per file:

- **Free-form text** (`[code.style]`, `[code.patterns]`, `[code.tests]`,
  `[agent_use]`, …) — agent guidance, sent as system prompt.
- **Lints** (`[[lints]]`) — regex-based, advisory, run after diff
  apply.

Lint fields:

| Field      | Type       | Effect                                              |
| ---------- | ---------- | --------------------------------------------------- |
| `name`     | string     | Identifier shown in finding output.                 |
| `deny`     | regex      | Fires when the pattern is **present**.              |
| `require`  | regex      | Fires when the pattern is **absent** (paired with `preceding`). |
| `preceding`| regex      | When set with `require`, the line above must match. |
| `paths`    | glob list  | Files to consider. Empty = all.                     |
| `exclude`  | glob list  | Files to skip.                                      |
| `severity` | string     | `info` · `warn` · `block` (advisory display).       |
| `message`  | string     | Surfaced verbatim in the finding.                   |

Full reference: [`docs/guides/rules.md`](../../docs/guides/rules.md).
