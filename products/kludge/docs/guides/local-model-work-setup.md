# The local model at work: setup checklist

The short path from a work Mac with kludge to commit and PR drafts by
the in-process model. Why each step is what it is, and every setting:
[local-model.md](local-model.md).

The local model drafts **commit messages** (`llama3.2-3b-v3`) and **PR
descriptions and reviews** (`llama3.2-3b-v4`). Coding stays on Copilot,
which also drafts whatever the local model can't. Help questions about
kludge need no model: they are answered by the key search (`kludge
keys`). Nothing runs as a server: the model loads inside the kludge
server on the first draft and drops out of memory after 15 idle minutes.

## 1. Upgrade kludge

```sh
git fetch --tags && git checkout vX.Y.Z      # the newest tag
./scripts/install.sh --upgrade
kludge server restart
cargo clean
```

macOS asks once whether kludge may read its store key: enter the login
password and choose **Always Allow**.

## 2. Install the two models

The repo is private, so `kludge fetch-models --llm` cannot download them
itself. Fetch the tarballs with `gh`, then install from the files:

```sh
gh release download models-v3 -R dhishumb/kludge -p 'llama3.2-3b-v3.tar.gz'
gh release download models-v4 -R dhishumb/kludge -p 'llama3.2-3b-v4.tar.gz'
kludge fetch-models --llm --from llama3.2-3b-v3.tar.gz
kludge fetch-models --llm --from llama3.2-3b-v4.tar.gz
```

Each file is checked against its sha256 and unpacked into
`~/.kludge/models/llm/<model>/`; the tarballs can be deleted afterwards.
If `gh` cannot reach the releases from the work network, run the two
`gh` lines at home and carry the files over.

## 3. Add the agents

`kludge config edit`. A draft tries every agent holding its role **in
this order**, so the local ones come first:

```toml
[[agents]]
name  = "local"            # v3: commit messages
kind  = "local"
roles = ["commit"]

[[agents]]
name  = "local-pr"         # v4: PR descriptions and review comments
kind  = "local"
model = "llama3.2-3b-v4"
roles = ["pr_comment"]

[[agents]]
name        = "copilot-cheap"
kind        = "acp"
command     = ["copilot", "--acp", "--model", "<the cheapest model your org allows>", "--reasoning-effort", "low"]
roles       = ["commit", "pr_comment"]
description = ""           # reached only through roles, never by the chat router

[[agents]]
name        = "copilot"
kind        = "acp"
command     = ["copilot", "--acp"]
roles       = ["commit", "pr_comment"]
description = "write, refactor, debug or review code"
```

For `copilot-cheap`, pick the model with the lowest premium-request
multiplier from the Copilot CLI's `/model` list. Leave `[router.local]`
alone: its defaults already name v3.

## 4. Check it

- `kludge server status` reads `llm: not loaded` until the first draft,
  then `llm: llama3.2-3b-v3 resident (metal), ...`.
- Draft a commit in the Git tab: the status line names the agent that
  drafted it.

## What happens by itself

- A change over 400 changed lines goes to Copilot (`[router.local]
  max_change_lines`).
- A local PR draft that names a file or identifier the diff lacks is
  re-drafted by Copilot (`[router.local] pr_guard`).
- If the model fails to load, the next agent drafts and the status line
  says why.

## Roll back

Remove `"commit"` / `"pr_comment"` from the local agents' roles (or
delete them) and save: the next draft goes to Copilot. The model files
can stay; with no local turn they are never loaded.
