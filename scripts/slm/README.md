# scripts/slm - build the local model (home Mac only)

`build-model.sh` turns a bf16 Hugging Face base model plus a training set
into the tarball `kludge fetch-models --llm` installs. It is the home half of
`docs/plans/local-model.md` (Design 5); nothing here runs at work.

```
mlx_lm lora (bf16 base) -> mlx_lm fuse --dequantize -> convert_hf_to_gguf.py (bf16 GGUF)
  -> llama-quantize Q4_K_M -> sha256 -> tar.gz (split in two over 1.9 GiB)
```

## One-time setup

```sh
mkdir -p ~/.kludge/slm/{venv,tools,base,out}
python3 -m venv ~/.kludge/slm/venv
~/.kludge/slm/venv/bin/pip install mlx-lm huggingface_hub gguf transformers \
    sentencepiece protobuf safetensors numpy torch        # torch: convert_hf_to_gguf.py imports it
brew install llama.cpp                                    # llama-quantize
```

`convert_hf_to_gguf.py` comes from the llama.cpp source at the commit the brew
bottle was built from (`llama-cli --version` prints it: `build 11429, commit
d81235049`). Put the script **and its siblings** (`conversion/`, `gguf-py/`) in
`~/.kludge/slm/tools/llama.cpp-<commit>/`:

```sh
curl -L https://codeload.github.com/ggml-org/llama.cpp/tar.gz/<commit> | tar xz   # in a scratch dir
cp -R llama.cpp-<commit>/{convert_hf_to_gguf.py,conversion,gguf-py} ~/.kludge/slm/tools/llama.cpp-<commit>/
```

Bases (bf16 safetensors), each in its own directory:

```sh
~/.kludge/slm/venv/bin/hf download Qwen/Qwen3-4B-Instruct-2507 --local-dir ~/.kludge/slm/base/qwen3-4b-instruct-2507
~/.kludge/slm/venv/bin/hf download unsloth/Llama-3.2-3B-Instruct --local-dir ~/.kludge/slm/base/llama3.2-3b-instruct
```

(`meta-llama/` is gated; `unsloth/` mirrors the same weights, without a
LICENSE file - pass `--license <file>`.)

## Use

```sh
# vanilla conversion only (the bake-off)
scripts/slm/build-model.sh --no-train \
    --base ~/.kludge/slm/base/qwen3-4b-instruct-2507 --out ~/.kludge/slm/out/qwen3-4b-vanilla

# train on a dataset (kludge slm dataset writes ~/.kludge/slm/data/<stamp>/{train,valid}.jsonl)
scripts/slm/build-model.sh --iters 600 \
    --base ~/.kludge/slm/base/qwen3-4b-instruct-2507 \
    --data ~/.kludge/slm/data/<stamp> --out ~/.kludge/slm/out/qwen3-4b-trained

# one model for commits and chat (6.3): both sets mixed, the best checkpoint fused
kludge slm dataset --all                     # -> ~/.kludge/slm/data/<stamp>/
kludge slm dataset --set chat --n 400        # -> ~/.kludge/slm/data/<stamp>-chat/
SAVE_EVERY=50 scripts/slm/build-model.sh --iters 600 --fuse-best \
    --base ~/.kludge/slm/base/llama3.2-3b-instruct --license <Meta's LICENSE> \
    --data ~/.kludge/slm/data/<stamp> --data ~/.kludge/slm/data/<stamp>-chat \
    --out ~/.kludge/slm/out/llama3.2-3b-trained
```

Flags: `--base` `--data` (repeatable) `--out` `--iters` (default 600) `--fuse-best` `--no-train` `--license`.
Environment: `LEARNING_RATE` (1e-5), `NUM_LAYERS` (16), `BATCH_SIZE` (2), `GRAD_ACCUM` (1), `RESUME_ADAPTER` (continue from a checkpoint),
`MAX_SEQ` (4096), `SAVE_EVERY` (100), `CONVERT_PY`, `LLAMA_QUANTIZE`, `SLM_VENV`.

- **Mixing sets.** `--data` given more than once: each set's `train.jsonl`
  lines are concatenated and shuffled (seed 7) into `<out>/work/data/`,
  and the same for `valid.jsonl`; one `--data` is used as it is.
- **The best checkpoint.** Training writes a checkpoint and a validation
  loss every `SAVE_EVERY` iterations and logs to `<out>/train.log`.
  `--fuse-best` reads the `Iter N: Val loss X` lines and fuses the
  checkpoint with the lowest loss (`adapters/000NNNN_adapters.safetensors`,
  copied into `work/best-adapter/` with `adapter_config.json`) instead of
  the last; `SOURCE` in the tarball names the iteration.

Each command is printed (`+ ...`) before it runs; `set -euo pipefail` stops
at the first failure. LoRA trains on the bf16 base with the prompt masked
(`--mask-prompt`: the loss is the commit message only).

## Output (`--out <dir>`)

| File | |
|---|---|
| `model.gguf` | the Q4_K_M model - point `[router.local] path` or an agent's `model` at it to try it |
| `<name>.tar.gz` or `.tar.gz.part1` + `.part2` | `model.gguf`, `LICENSE`, `SOURCE` at the root, which is what `fetch-models --llm` extracts; over 1.9 GiB the tarball is cut into byte-exact parts (join in order, then unpack) |
| `SHA256SUMS` | the GGUF's sha256 and the **whole** tarball's (parts concatenated), the `[router.local] sha256` |
| `adapters/` | the LoRA adapters (training runs only) |
| `work/` | scratch (the fused model); safe to delete |

The last lines print `release_asset = [...]` and `sha256 = ...` for the
`[router.local]` block. Releasing (`gh release create models-v2`) is a
separate, manual step.

## Rating drafts later (`rate-drafts.py`)

`kludge slm eval` rates while it drafts. To draft now and rate later, run it
with `--no-rate` and then:

```sh
python3 -I scripts/slm/rate-drafts.py ~/.kludge/slm/evals/<stamp>.json
```

Each commit shows its files, the real message and the drafts as `A` / `B` /
`C`... (the file's own shuffled labels; agent names only in the final table).
`1`-`3` per draft (3 commit as-is, 2 small edits, 1 unusable); Ctrl-D stops
early and keeps what was rated. It prints the `slm eval` summary (mean, share
of 3s, share of 2s+3s, p50 latency, per size bucket) and writes
`<stamp>.rated.json` beside the input.
