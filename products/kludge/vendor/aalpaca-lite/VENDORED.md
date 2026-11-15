# aalpaca-lite: what was vendored, what was cut, how to re-sync

aalpaca (`~/source/alpaca`, https://github.com/dhishumb/aalpaca, MIT, the
owner's own) is a local inference server. kludge needs only its engine,
to run one small llama-family chat model in-process for agents of
`kind = "local"` (`crates/kludge-agents/src/local.rs`). This directory is
a copy, not a dependency: kludge has no cross-repo path dependencies, and
this repo never edits aalpaca's.

## Source

- **Commit `6252f9b`** (aalpaca 1.1.0). Its working tree had uncommitted
  changes; none were copied.
- Taken with `git archive 6252f9b` of a clone of `~/source/alpaca` (the
  session's sandbox refuses `git -C ~/source/alpaca`; a clone's
  `git archive 6252f9b` gives the same tree), extracted into a scratch
  directory and copied from there.
- `LICENSE` is upstream's MIT licence, unchanged.

## What was taken (path here <- path upstream)

Seven leaf crates, `src/` only, every file unchanged except as listed
under "Cuts" (their own `#[cfg(test)]` modules are kept and run in the
kludge workspace):

| Here | Upstream | Lines (rs / metal) |
|---|---|---|
| `crates/aalpaca-gguf/src/` | `crates/aalpaca-gguf/src/` | 1,137 |
| `crates/aalpaca-tensor/src/` | `crates/aalpaca-tensor/src/` | 1,032 |
| `crates/aalpaca-quant/src/` | `crates/aalpaca-quant/src/` | 3,446 |
| `crates/aalpaca-tokenize/src/` | `crates/aalpaca-tokenize/src/` | 3,522 |
| `crates/aalpaca-sample/src/` | `crates/aalpaca-sample/src/` | 7,402 |
| `crates/aalpaca-kernels-portable/src/` | `kernels/aalpaca-kernels-portable/src/` | 7,604 |
| `crates/aalpaca-kernels-metal/src/` | `kernels/aalpaca-kernels-metal/src/` | 4,706 / 4,743 |

The llama engine, from `crates/aalpaca-engine/src/`:

| Here | Upstream | Lines |
|---|---|---|
| `src/llama/config.rs` | `llama/config.rs` (unchanged) | 943 |
| `src/llama/weights.rs` | `llama/weights.rs` (unchanged) | 847 |
| `src/llama/forward.rs` | `llama/forward.rs` (2 lines, below) | 2,368 |
| `src/llama/kv_cache.rs` | `llama/kv_cache.rs` (the rows mapped, below) | 216 |
| `src/llama/metal.rs` | `llama/metal.rs` (3 cuts, below) | 4,640 |
| `src/memory.rs` | `memory.rs` (cut to the Metal account) | 87 |
| `src/vision.rs` | `vision/mod.rs`: `ImageSpan`, `snap_out_of_spans` only | 32 |
| `src/opts.rs` | `aalpaca-registry`: `KvCacheType`, `GpuTuning` only | 43 |
| `src/llama/test_support.rs` | `spec_scheduler.rs` tests: `tiny_cfg`, `tiny_weights` | 70 |
| `src/lib.rs` (`EngineError`) | `lib.rs`: `EngineError`'s variants these files use, `From<MetalError>` | 80 |

Written for kludge (KLUDGE-NEW):

- `src/model.rs` (634 lines) - the sync `Model` front that replaces
  upstream's `llama/backend.rs` (the one engine file tied to policy):
  `Model::load` (Metal when it starts, else the CPU path; one rayon pool
  per model), `generate` / `generate_json` (the JSON / JSON-schema
  constraint over `aalpaca_sample::OutputConstraint`, upstream's
  `TokenConstraint::accepts` value arm), `resident_bytes`, prefix reuse of
  the last call's K/V, `reset`, `logits_after` (the tests').
- `src/template.rs` (363) - the chat templates; see "Templates".
- `src/fixture.rs` (155) - the tiny deterministic GGUF the tests build.
- `tests/model.rs`, `tests/real.rs` (314) and `tests/fixtures/`,
  `src/template_fixtures/`.

In all: 39,643 lines of Rust (of them 1,509 written for kludge, 314 of
tests) and 4,743 of Metal shading language.

## Cuts, and why

Whole crates dropped: `aalpaca-policy`, `-protocol`, `-registry`
(except the two types in `opts.rs`), `-catalog`, `-server`, `-cli`,
`-tui`, `-core` (the runner: templates, tool calls, think handling,
residency, DLP), `kernels-vulkan`, `ffi`, the examples. kludge has one
model, one caller, no HTTP API, no policy and no Linux GPU.

From the engine: `backend.rs` (policy, audit records, the async
`Backend` trait), `scheduler.rs` / `spec_scheduler.rs` / `llama/spec.rs`
/ `llama/gpu_sched.rs` (multi-session batching, speculative decoding),
`llama/vulkan.rs`, `bert*.rs`, `whisper/`, `vision/` (but the two items
above), `support.rs`, `cpu_threads.rs` (the global rayon pool; `Model`
owns a pool instead), `stub.rs`, the engine's own `tests/`.

Inside the kept files (each marked `KLUDGE-CUT` / `KLUDGE-MOVED`):

- `llama/metal.rs`:
  - `use aalpaca_registry::{GpuTuning, KvCacheType, RuntimeConfig}` ->
    `use crate::opts::{GpuTuning, KvCacheType}`;
  - `MetalOptions::from_runtime` removed (the registry's `[runtime]`
    table; kludge builds `MetalOptions` directly);
  - `impl GpuForward for MetalForward` removed (`gpu_sched` is cut;
    `Model` drives slot 0 through the inherent methods).
- `llama/forward.rs`: `super::backend::DEFAULT_SESSION_CONTEXT_CAP` ->
  `super::DEFAULT_SESSION_CONTEXT_CAP` (now in `llama/mod.rs`);
  `crate::spec_scheduler::tests::` -> `crate::llama::test_support::`.
- `memory.rs`: the Vulkan half, the device / CPU budgets and the `/proc`
  readers (the runner's admission checks).
- `llama/kv_cache.rs` (KLUDGE-PATCH): each layer's K and V rows live in an
  anonymous mapping (`Rows`, `memmap2::MmapMut::map_anon`, deref to
  `[f32]`) instead of a `Vec<f32>`. macOS's malloc keeps freed large
  blocks in its large cache, so a dropped CPU model's touched K/V (up to
  1.9 GB at an 8k window) stayed charged to the process: measured with
  `tests/real.rs`'s `probe_rss_after_drop`, 326 MB kept after a 1,450-token
  prompt (none under `MallocLargeCache=0`, and
  `malloc_zone_pressure_relief` released 0 bytes); with the mapping, 5 MB.
- `src/model.rs` (KLUDGE-PATCH, two hunks; the file is kludge's own, the
  tag marks what a sampler change upstream must keep): `GenOpts::ban_first`
  (`Vec<u32>`, default empty) - those ids' logits are set to -inf before
  the first token is sampled, at decode step 0 only, so greedy takes the
  next best and every later step is as before. kludge's local help turn
  bans its fixed refusal's first token on a `second_look_mode = "force"`
  second look. Test: `tests/model.rs`
  `ban_first_masks_only_the_first_sampled_token`.
- `aalpaca-kernels-metal`: `whisper.rs` and `shaders/whisper.metal`
  (speech), their `include_str!` and the two kernel names in
  `shader_source_has_every_kernel`. `vision.metal` stays: three pub ops
  name its kernels; the llama path never calls them.
- Manifests: every `*.workspace = true` replaced by the versions
  upstream's workspace pinned (`bytemuck 1` + derive, `half 2` +
  bytemuck, `thiserror 2`, `rayon 1`, `memmap2 0.9`, `regex 1`, `tracing
  0.1`, `serde_json 1`, `objc2 0.6`, `objc2-foundation 0.3`,
  `objc2-metal 0.3` with upstream's feature lists); `version` / `edition`
  / `license` follow kludge's workspace; `publish = false`. The only crate
  new to kludge's lockfile is `objc2-metal` (0.3.2).
- Release profile: kludge builds at `opt-level = "s"`; the root
  `Cargo.toml` overrides these eight packages to `opt-level = 3` (hot
  kernels).

## Templates

Upstream renders a GGUF's `tokenizer.chat_template` with `minijinja`
plus Python-compat shims (1,300 lines). kludge runs two families, so
`template.rs` reads the template only to classify it and writes the
format in code: Llama 3 (`<|start_header_id|>`; the system header's
`Today Date` is the template's own `date_string` default, `26 Jul
2024`, as a render without `strftime_now` gives it - deterministic, so
prefix reuse and training never see the calendar) and ChatML (Qwen 2 /
2.5 with its default system message read from the template; any
template naming `<think>` gets the empty `<think>\n\n</think>\n\n` block
with thinking off, upstream's `render_chat` rule; one whose generation
prompt opens `<think>` keeps it open with thinking on). Message text is
protected first (`aalpaca_tokenize::text_mark::protect`), so a control
string in a diff stays text.

`src/template_fixtures/*.jinja` are the real templates of ollama's
`llama3.2:3b`, `llama3.1:8b` and `qwen3:4b` GGUFs; `*.rendered` are
upstream's minijinja renders of them (harness below). The tests compare
byte for byte. Ollama's `qwen3:4b` template has no `enable_thinking`
switch and opens `<think>\n` in its generation prompt: the always-thinking
build.

## The upstream recordings (made once; only the outputs are checked in)

In the scratch copy from `git archive 6252f9b` (never in
`~/source/alpaca`), two throwaway tests were added and run with that
tree's own `Cargo.lock`, `--offline`:

1. `crates/aalpaca-engine/tests/kludge_ref.rs`: writes the fixture with a
   byte-identical copy of `src/fixture.rs` (seed 7, the Llama 3 test
   template), runs upstream's sequential CPU `llama::forward` over 14
   fixed ids, records the logits after 4 and after 14 tokens, the file's
   sha256 and `Tokenizer::encode` of a fixed text ->
   `tests/fixtures/upstream-logits.json`.
   `the_forward_pass_matches_the_upstream_engine` rebuilds the fixture,
   checks the sha256 (the same bytes), the tokenizer ids, and the logits
   through this crate's chunked prefill within 1e-4.
2. A `#[cfg(test)] mod kludge_ref` appended to
   `crates/aalpaca-core/src/template.rs`: opens the three ollama blobs
   read-only, writes their templates and renders them with that module's
   `environment` (no `date_string`, `enable_thinking` false / true, and
   `render_chat`'s think-off post-processing) -> `src/template_fixtures/`.

## Re-syncing with a newer aalpaca

1. `git archive <new commit>` of a clone into a scratch dir.
2. `diff -ru <scratch>/crates/aalpaca-<x>/src crates/aalpaca-<x>/src` for
   each leaf crate (`kernels/` for the two kernel crates) and
   `<scratch>/crates/aalpaca-engine/src/llama/<f>.rs src/llama/<f>.rs`;
   the only expected differences are the `KLUDGE-*` hunks above.
3. Copy the new files over, re-apply the cuts (grep `KLUDGE-` here), add
   any new upstream dependency to the manifests explicitly.
4. Re-record `tests/fixtures/upstream-logits.json` and the template
   renders with the harness above at the new commit, then
   `cargo test -p aalpaca-lite` (the Metal agreement test runs on macOS).
5. Update the commit in this file and in `Cargo.toml`'s header.
