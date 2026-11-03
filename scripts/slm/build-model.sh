#!/usr/bin/env bash
# Build the local model: LoRA train -> fuse -> GGUF -> Q4_K_M -> tarball.
# Home Mac only. See scripts/slm/README.md and docs/plans/local-model.md (Design 5).
#
#   build-model.sh --base <bf16 hf dir> --out <dir> [--data <dir>] [--iters N] [--no-train]
#
# Needs: ~/.kludge/slm/venv (mlx-lm, torch, gguf, transformers, sentencepiece),
# llama-quantize (brew install llama.cpp) and llama.cpp's convert_hf_to_gguf.py
# (default ~/.kludge/slm/tools/llama.cpp-*/convert_hf_to_gguf.py).
set -euo pipefail

SLM="${KLUDGE_SLM_DIR:-$HOME/.kludge/slm}"
VENV="${SLM_VENV:-$SLM/venv}"
QUANTIZE="${LLAMA_QUANTIZE:-llama-quantize}"
SPLIT_AT=$((1900 * 1024 * 1024)) # 1.9 GiB-ish: GitHub's per-file limit is 2 GiB
LEARNING_RATE="${LEARNING_RATE:-1e-5}"
NUM_LAYERS="${NUM_LAYERS:-16}"
BATCH_SIZE="${BATCH_SIZE:-2}"
GRAD_ACCUM="${GRAD_ACCUM:-1}" # BATCH_SIZE=1 GRAD_ACCUM=2 halves the peak GPU memory for the same effective batch
MAX_SEQ="${MAX_SEQ:-4096}"
RESUME_ADAPTER="${RESUME_ADAPTER:-}" # a checkpoint (adapters/0000100_adapters.safetensors) to continue from after a crash

usage() {
  cat <<'USAGE'
usage: build-model.sh --base <dir> --out <dir> [--data <dir>] [--iters N] [--no-train] [--license <file>]
  --base     bf16 Hugging Face model directory (safetensors)
  --out      output directory (created); gets model.gguf, the tarball(s), SHA256SUMS
  --data     directory with train.jsonl and valid.jsonl (chat "messages" lines); needed unless --no-train
  --iters    LoRA iterations (default 600)
  --no-train convert the vanilla base only (no LoRA, no fuse)
  --license  LICENSE file for the tarball (default: the base's LICENSE*)
Env: LEARNING_RATE (1e-5) NUM_LAYERS (16) BATCH_SIZE (2) GRAD_ACCUM (1) MAX_SEQ (4096; the longest prompt+reply must fit or its
     masked reply is cut and the loss is nan) RESUME_ADAPTER CONVERT_PY LLAMA_QUANTIZE SLM_VENV
USAGE
}

BASE="" DATA="" OUT="" ITERS=600 TRAIN=1 LICENSE_FILE=""
while [ $# -gt 0 ]; do
  case "$1" in
    --base) BASE="$2"; shift 2 ;;
    --data) DATA="$2"; shift 2 ;;
    --out) OUT="$2"; shift 2 ;;
    --iters) ITERS="$2"; shift 2 ;;
    --no-train) TRAIN=0; shift ;;
    --license) LICENSE_FILE="$2"; shift 2 ;;
    -h | --help) usage; exit 0 ;;
    *) echo "unknown flag: $1" >&2; usage >&2; exit 2 ;;
  esac
done
[ -n "$BASE" ] && [ -n "$OUT" ] || { usage >&2; exit 2; }
[ -d "$BASE" ] || { echo "no such base: $BASE" >&2; exit 2; }
if [ "$TRAIN" = 1 ]; then
  [ -n "$DATA" ] || { echo "--data is required unless --no-train" >&2; exit 2; }
  [ -f "$DATA/train.jsonl" ] && [ -f "$DATA/valid.jsonl" ] || { echo "$DATA needs train.jsonl and valid.jsonl" >&2; exit 2; }
fi

PY="$VENV/bin/python"
[ -x "$PY" ] || { echo "no venv at $VENV (python3 -m venv, pip install mlx-lm torch gguf transformers sentencepiece)" >&2; exit 2; }
command -v "$QUANTIZE" >/dev/null || { echo "$QUANTIZE not found (brew install llama.cpp)" >&2; exit 2; }
CONVERT="${CONVERT_PY:-}"
if [ -z "$CONVERT" ]; then
    for f in "$SLM"/tools/llama.cpp-*/convert_hf_to_gguf.py; do [ -f "$f" ] && CONVERT="$f"; done
fi
[ -f "$CONVERT" ] || { echo "convert_hf_to_gguf.py not found (set CONVERT_PY)" >&2; exit 2; }
CONVERT_DIR="$(dirname "$CONVERT")"

run() { echo "+ $*" >&2; "$@"; }

mkdir -p "$OUT"
WORK="$OUT/work"
mkdir -p "$WORK"

SRC="$BASE"
if [ "$TRAIN" = 1 ]; then
  resume=()
  [ -z "$RESUME_ADAPTER" ] || resume=(--resume-adapter-file "$RESUME_ADAPTER")
  run "$PY" -m mlx_lm lora --model "$BASE" --train --data "$DATA" "${resume[@]}" \
    --iters "$ITERS" --batch-size "$BATCH_SIZE" --grad-accumulation-steps "$GRAD_ACCUM" --num-layers "$NUM_LAYERS" \
    --learning-rate "$LEARNING_RATE" --max-seq-length "$MAX_SEQ" \
    --mask-prompt --grad-checkpoint --steps-per-report 10 --steps-per-eval 100 \
    --save-every 100 --adapter-path "$OUT/adapters" --seed 7
  run "$PY" -m mlx_lm fuse --model "$BASE" --adapter-path "$OUT/adapters" \
    --save-path "$WORK/fused" --dequantize
  SRC="$WORK/fused"
fi

# convert_hf_to_gguf.py imports its sibling `conversion` package and gguf-py.
echo "+ PYTHONPATH=$CONVERT_DIR/gguf-py $PY $CONVERT $SRC --outtype bf16 --outfile $WORK/model-bf16.gguf" >&2
PYTHONPATH="$CONVERT_DIR/gguf-py" "$PY" "$CONVERT" "$SRC" --outtype bf16 --outfile "$WORK/model-bf16.gguf"
run "$QUANTIZE" "$WORK/model-bf16.gguf" "$WORK/model.gguf" Q4_K_M

# model.gguf lands in a fresh name, then moves into place (never overwrite in place).
run mv "$WORK/model.gguf" "$OUT/model.gguf"

# Tarball: model.gguf + LICENSE + SOURCE at the root (what fetch-models --llm extracts).
PKG="$WORK/pkg"
rm -rf "$PKG"
mkdir -p "$PKG"
cp "$OUT/model.gguf" "$PKG/model.gguf"
if [ -n "$LICENSE_FILE" ]; then
  cp "$LICENSE_FILE" "$PKG/LICENSE"
else
  lic=""
  for f in "$BASE"/LICENSE*; do [ -f "$f" ] && { lic="$f"; break; }; done
  if [ -n "$lic" ]; then
    cp "$lic" "$PKG/LICENSE"
  else
    echo "warning: no LICENSE in $BASE; writing a pointer (pass --license <file>)" >&2
    printf 'Base model: %s\nNo licence file shipped with the base directory; see the base model card.\n' "$(basename "$BASE")" >"$PKG/LICENSE"
  fi
fi
{
  echo "base: $(basename "$BASE")"
  if [ "$TRAIN" = 1 ]; then
    echo "trained: LoRA, $ITERS iters, data $DATA (train $(wc -l <"$DATA/train.jsonl" | tr -d ' ') lines)"
  else
    echo "trained: no (vanilla conversion)"
  fi
  echo "quant: Q4_K_M"
  echo "built: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
} >"$PKG/SOURCE"

NAME="$(basename "$OUT")"
TAR="$OUT/$NAME.tar.gz"
run tar -C "$PKG" -czf "$TAR" model.gguf LICENSE SOURCE

SIZE="$(stat -f %z "$TAR")"
if [ "$SIZE" -gt "$SPLIT_AT" ]; then
  # Raw byte split of the tarball: fetch-models joins .part1 + .part2 in order, then unpacks.
  run split -b "$SPLIT_AT" -a 1 "$TAR" "$TAR.part"
  i=1
  for f in "$TAR".part?; do
    run mv "$f" "$TAR.part$i"
    i=$((i + 1))
  done
  rm -f "$TAR"
  TAR_SHA="$(cat "$TAR".part? | shasum -a 256 | cut -d' ' -f1)"
  ASSETS=""
  for f in "$TAR".part?; do ASSETS="${ASSETS:+$ASSETS, }\"$(basename "$f")\""; done
else
  TAR_SHA="$(shasum -a 256 "$TAR" | cut -d' ' -f1)"
  ASSETS="\"$(basename "$TAR")\""
fi
GGUF_SHA="$(shasum -a 256 "$OUT/model.gguf" | cut -d' ' -f1)"
{
  echo "$GGUF_SHA  model.gguf"
  echo "$TAR_SHA  (whole tarball: $ASSETS)"
} >"$OUT/SHA256SUMS"

rm -rf "$WORK/model-bf16.gguf" "$PKG"
echo "done: $OUT/model.gguf ($(stat -f %z "$OUT/model.gguf") bytes)"
echo "release_asset = [$ASSETS]"
echo "sha256 (of the whole asset) = $TAR_SHA"
