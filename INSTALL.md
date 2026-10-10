# Installing kludge

Three install paths, pick the one that matches your network:

| Path                            | When to pick                                                      |
| ------------------------------- | ----------------------------------------------------------------- |
| [Standard](#standard)           | You can reach GitHub Releases from the install machine.            |
| [Restricted network](#restricted-network) | The install machine can't hit GitHub Releases (corp proxy, air-gap). |
| [From source](#from-source)     | Your platform isn't on the release page, or you want a custom build. |

The README's [Quick start](README.md#quick-start) covers the Standard
path in more detail. This file zooms in on the restricted-network
recipe and the post-install validation that catches the common
misconfiguration of the bundled embedder.

---

## Standard

```sh
VERSION=2.0.1
TRIPLE=aarch64-apple-darwin   # adjust if other triples are published

curl -L -O https://github.com/dhishumb/kludge/releases/download/v${VERSION}/kludge-${VERSION}-${TRIPLE}.tar.gz
curl -L -O https://github.com/dhishumb/kludge/releases/download/v${VERSION}/kludge-${VERSION}-${TRIPLE}.tar.gz.sha256
shasum -a 256 -c kludge-${VERSION}-${TRIPLE}.tar.gz.sha256

tar xzf kludge-${VERSION}-${TRIPLE}.tar.gz
cd kludge-${VERSION}-${TRIPLE}
KLUDGE_BIN=./kludge ./scripts/install.sh            # → ~/.local/bin/kludge

kludge init                                          # interactive first-run setup
kludge fetch-models                                  # only if you picked `bundled`
```

`kludge init` will offer to invoke `fetch-models` for you when you
pick the bundled embedder — accept and you're done.

---

## Restricted network

For installs where the box can't reach `github.com/dhishumb/kludge/releases/download/...`
at runtime — but you (or a teammate) can grab files on a different
machine and copy them across (USB stick, internal mirror, …). The
v2.0.1 release page has the embedder model as a sibling tarball, so
one trip to GitHub gets both halves.

### What to download at home

From <https://github.com/dhishumb/kludge/releases/tag/v2.0.1>:

```
kludge-2.0.1-aarch64-apple-darwin.tar.gz             29 MB
kludge-2.0.1-aarch64-apple-darwin.tar.gz.sha256      105 B
kludge-models-bge-small-en-v1.5.tar.gz               78 MB
kludge-models-bge-small-en-v1.5.tar.gz.sha256        105 B
```

Copy all four to the install machine, all in the same directory.

### Install on the restricted machine

```sh
# 0. Verify provenance — `.sha256` files were generated alongside.
shasum -a 256 -c kludge-2.0.1-aarch64-apple-darwin.tar.gz.sha256
shasum -a 256 -c kludge-models-bge-small-en-v1.5.tar.gz.sha256
# Both should print "OK".

# 1. Install the binary.
tar xzf kludge-2.0.1-aarch64-apple-darwin.tar.gz
cd kludge-2.0.1-aarch64-apple-darwin
KLUDGE_BIN=./kludge ./scripts/install.sh            # → ~/.local/bin/kludge
cd ..

# 2. Drop the model into the place fastembed will look for it.
#    Path matters: <model_dir>/<model_name>/{model.onnx,tokenizer.json,...}
mkdir -p ~/.kludge/models/bge-small-en-v1.5
tar xzf kludge-models-bge-small-en-v1.5.tar.gz -C ~/.kludge/models/bge-small-en-v1.5

# 3. Sanity-check the layout — should list 5 files.
ls ~/.kludge/models/bge-small-en-v1.5/
# Expected: model.onnx  tokenizer.json  config.json  special_tokens_map.json  tokenizer_config.json

# 4. Run the first-run wizard.
kludge init
```

### What to answer in `kludge init`

| Prompt                                              | Type                                                                      |
| --------------------------------------------------- | ------------------------------------------------------------------------- |
| Profile name `[blank]`                              | `work` (or whatever; blank is fine)                                       |
| Pick `[1]` (embedding backend)                      | `3` *(or type `bundled`)*                                                 |
| Bundled model name `[bge-small-en-v1.5]`            | press Enter — matches the directory you created                            |
| Download the bundled model now via `kludge fetch-models`? `[Y/n]` | **`n`** — say NO; you already have the files locally    |

The wizard defaulting to "yes" on the last prompt would try to hit
GitHub Releases — which is exactly what your network is blocking.
Saying no skips the network call; the model is already in place.

### Launch + smoke test

```sh
kludge
```

In chat (focus with `i`), confirm the embedder works:

```
!index
```

If the bundled backend is wired correctly, the transcript shows
`indexing <root> …` and a chunk count — no `connect to
localhost:11434` errors (that'd mean it's still trying ollama).
`!search <query>` afterwards confirms vectors got persisted.

---

## From source

```sh
git clone https://github.com/dhishumb/kludge
cd kludge
git checkout v2.0.1                  # pin to the latest tagged release
./scripts/install.sh                  # builds release + installs to ~/.local/bin
```

First build is ~7 minutes (release profile + LTO + strip). Subsequent
builds are seconds via cargo's incremental cache.

If you want the bundled embedder on a source build, grab the model
tarball separately (or run `kludge fetch-models` afterwards if your
network allows):

```sh
mkdir -p ~/.kludge/models/bge-small-en-v1.5
curl -L https://github.com/dhishumb/kludge/releases/download/models-v1/kludge-models-bge-small-en-v1.5.tar.gz \
  | tar xz -C ~/.kludge/models/bge-small-en-v1.5
```

---

## Troubleshooting

**`protocol mismatch: server speaks vN … client speaks vM`** — a kludge
server from a previous install is still running. `scripts/install.sh`
stops it for you, so you'll normally only see this after replacing the
binary by hand (or with `KLUDGE_SKIP_SERVER_STOP=1`). Fix:

```sh
kludge server restart
```

**`timed out waiting for the kludge server to start`** — the daemon
failed during startup. It logs to `~/.kludge/server.log`; the usual
causes are a failed 3.x store migration (the chat pane and the log say
why; `kludge migrate-lance` retries), or a
bad `[router.embeddings]` backend. `kludge --standalone` runs
single-process and will surface the same error inline.

**`fetch-models: needs both release_tag and release_asset`** —
your config was written by v2.0 (or earlier) and left those fields
empty. Either:

- `kludge init --force` to regenerate (the old text stays in the
  `config` document's history), OR
- pass `kludge fetch-models --tag models-v1` once, OR
- `kludge config edit` and add to `[router.embeddings.bundled]`
  `release_tag = "models-v1"` and
  `release_asset = "kludge-models-bge-small-en-v1.5.tar.gz"`.

**`fastembed` errors mentioning a missing file** — the model isn't
where it expects. fastembed looks at
`<model_dir>/<model>/{model.onnx,tokenizer.json,config.json,…}`.
Most common mistake is extracting the tarball one directory too
shallow or too deep. The tarball is packed with the files at its
root, so the layout has to be:

```
~/.kludge/models/                       <- model_dir
└── bge-small-en-v1.5/                  <- model (matches [router.embeddings] model = "...")
    ├── model.onnx
    ├── tokenizer.json
    ├── config.json
    ├── special_tokens_map.json
    └── tokenizer_config.json
```

Override `model_dir` per-host via `KLUDGE_MODELS_DIR=...` env var
or `[router.embeddings.bundled] model_dir = "..."` in config.

**"connect to localhost:11434"-style errors after picking
`bundled`** — your config is still on `backend = "ollama"`. Confirm
with `kludge config export | grep -A2 'router.embeddings\]'`. Should
read `backend = "bundled"`. If not, re-run `kludge init --force`
or `kludge config edit`.

**Embedder works locally but not at work** — different config
between the two machines. The `config` document + `~/.kludge/models/`
are the load-bearing pieces: `kludge config export > config.toml` on
one, `kludge config import config config.toml` on the other, and copy
the models directory across.

## Where config lives (v3.8+)

Config is not a file any more. The documents `config`, `keymaps`,
`debug`, `rules` and `profile:<name>` are rows in the database at
`~/.kludge/kludge.db`, each with its last 20 versions kept. The install
seeds nothing; the first server start creates the database, and a
document you never saved loads its built-in default.

```sh
kludge config list                  # documents, last saved, history depth
kludge config edit [doc]            # $EDITOR on a copy; validated before saving
kludge config export [doc] > f.toml
kludge config import <doc> f.toml   # through a running server: saved + reloaded
```

Upgrading from v3.7 or earlier: on its first start the new server
imports `~/.kludge/{config,keymaps,debug,rules}.toml` and
`~/.kludge/profiles/*.toml`, once, and moves the files to
`~/.kludge/imported/` (never deletes them). A repo's own
`<repo>/.kludge/rules.toml` stays a file.

`$KLUDGE_CONFIG_PATH`, `$KLUDGE_DEBUG_CONFIG` and `$KLUDGE_RULES_PATH`
still name override *files* that win over the database — meant for
tests and isolated daemons, not everyday use.
