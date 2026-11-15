//! Llama weight loader.
//!
//! Weights come in two shapes:
//! - **Norm weights** (RMSNorm scales) are small, F32 in the source, read by
//!   element. We always dequantize them eagerly into `Vec<f32>`.
//! - **Matmul weights** (Q/K/V/O projections, FFN gate/up/down, LM head, and
//!   the token embedding) are large. The [`Weight`] enum keeps them in one of
//!   two forms:
//!     - `Weight::Q8_0` / `Q4_K` / `Q5_K` / `Q6_K` — the tensor's bytes
//!       in the memory-mapped GGUF, dequantized block-by-block inside the
//!       matmul kernel. No copy: the model's footprint is the file's pages
//!       the OS has faulted in, which it can drop under pressure.
//!     - `Weight::F32` — eagerly dequantized. Used only for native F32/F16
//!       source tensors.
//!
//! The token embedding is shared between the input embed lookup and (for
//! tied LM head models like Llama 3.2 / Qwen) the output projection — both
//! get `Arc<Weight>` clones of the same buffer.
//!
//! Tensor names follow the ggml convention:
//!
//! ```text
//! token_embd.weight             [n_embd, n_vocab]
//! output_norm.weight            [n_embd]
//! output.weight                 [n_embd, n_vocab]   (may be absent and tied to token_embd)
//! blk.{i}.attn_norm.weight      [n_embd]
//! blk.{i}.attn_q.weight         [n_embd, n_embd]
//! blk.{i}.attn_k.weight         [n_embd, n_kv_heads * head_dim]
//! blk.{i}.attn_v.weight         [n_embd, n_kv_heads * head_dim]
//! blk.{i}.attn_output.weight    [n_embd, n_embd]
//! blk.{i}.ffn_norm.weight       [n_embd]
//! blk.{i}.ffn_gate.weight       [n_embd, ffn_size]
//! blk.{i}.ffn_up.weight         [n_embd, ffn_size]
//! blk.{i}.ffn_down.weight       [ffn_size, n_embd]
//! ```
//!
//! `dims[0]` is the innermost (input) dim and `dims[1]` is the output dim;
//! element `(i, j)` is at `i * dims[0] + j`. That matches
//! `matmul_f32(weight, n_out=dims[1], n_in=dims[0], …)`.

use std::sync::Arc;

use aalpaca_gguf::{GgufFile, TensorInfo, TensorKind};
use aalpaca_quant::matmul::{Int8Kind, Q8Target, matmul_q8act_many, matmul_q8act_many_batched};
use aalpaca_quant::{
    dequantize, matmul_q3_k_f32, matmul_q3_k_f32_batched, matmul_q4_k_f32, matmul_q4_k_f32_batched,
    matmul_q5_k_f32, matmul_q5_k_f32_batched, matmul_q6_k_f32, matmul_q6_k_f32_batched,
    matmul_q8_0_f32, matmul_q8_0_f32_batched, q3_k, q4_k, q5_k, q6_k, q8_0,
};

use crate::EngineError;

use super::config::LlamaConfig;

/// A matmul weight in one of several storage forms. Quantized variants keep
/// the raw GGUF bytes and dequantize block-by-block inside the matmul kernel
/// (JIT dequant) to save memory and improve cache locality.
///
/// Variant names intentionally match canonical ggml names (`Q4_K`, `Q8_0`).
#[allow(non_camel_case_types)]
pub enum Weight {
    F32(Vec<f32>),
    Q8_0(Raw),
    Q3_K(Raw),
    Q4_K(Raw),
    Q5_K(Raw),
    Q6_K(Raw),
}

/// A quantized tensor's bytes: a range of the memory-mapped GGUF the
/// file keeps alive, or an owned buffer (tests, synthesized weights).
pub struct Raw {
    owner: Arc<dyn AsRef<[u8]> + Send + Sync>,
    start: usize,
    len: usize,
}

impl Raw {
    pub fn mapped(gguf: Arc<GgufFile>, start: usize, len: usize) -> Self {
        Self {
            owner: gguf,
            start,
            len,
        }
    }

    pub fn owned(bytes: Vec<u8>) -> Self {
        let len = bytes.len();
        Self {
            owner: Arc::new(bytes),
            start: 0,
            len,
        }
    }
}

impl std::ops::Deref for Raw {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &(*self.owner).as_ref()[self.start..self.start + self.len]
    }
}

/// One output of [`Weight::matmul_many`]: the weight, the byte offset of
/// its `[n_out, n_in]` matrix inside the tensor (0 for an ordinary
/// weight, `e * matrix_bytes` for expert `e` of a stacked expert tensor),
/// its `n_out`, and where its result goes.
pub struct MatmulTarget<'a> {
    pub weight: &'a Weight,
    pub byte_offset: usize,
    pub n_out: usize,
    pub out: &'a mut [f32],
}

impl<'a> MatmulTarget<'a> {
    /// The whole tensor as one `[n_out, n_in]` matrix.
    pub fn new(weight: &'a Weight, n_out: usize, out: &'a mut [f32]) -> Self {
        Self::at(weight, 0, n_out, out)
    }

    /// The `[n_out, n_in]` matrix `byte_offset` bytes into the tensor.
    pub fn at(weight: &'a Weight, byte_offset: usize, n_out: usize, out: &'a mut [f32]) -> Self {
        Self {
            weight,
            byte_offset,
            n_out,
            out,
        }
    }
}

impl Weight {
    /// The kind's int8 kernels and the bytes of the `[n_out, n_in]`
    /// matrix at `byte_offset`, for the kinds that have them.
    fn int8_at(&self, byte_offset: usize, n_out: usize, n_in: usize) -> Option<(Int8Kind, &[u8])> {
        let kind = match self {
            Weight::Q8_0(_) => Int8Kind::Q8_0,
            Weight::Q4_K(_) => Int8Kind::Q4_K,
            Weight::Q6_K(_) => Int8Kind::Q6_K,
            Weight::F32(_) | Weight::Q3_K(_) | Weight::Q5_K(_) => return None,
        };
        Some((kind, self.raw_at(byte_offset, n_out, n_in)))
    }

    /// The bytes of the `[n_out, n_in]` matrix `byte_offset` bytes into a
    /// quantized tensor (for a dense weight at offset 0, the whole
    /// tensor: the drivers assert the two lengths agree). Empty for F32.
    fn raw_at(&self, byte_offset: usize, n_out: usize, n_in: usize) -> &[u8] {
        let b: &[u8] = match self {
            Weight::F32(_) => return &[],
            Weight::Q8_0(b)
            | Weight::Q3_K(b)
            | Weight::Q4_K(b)
            | Weight::Q5_K(b)
            | Weight::Q6_K(b) => b,
        };
        &b[byte_offset..byte_offset + self.matrix_bytes(n_out, n_in)]
    }

    /// `out = w @ x` for every `(w, n_out, out)` sharing one input `x`
    /// of `n_in` (a layer's Q/K/V, or its gate and up): the values of one
    /// [`Weight::matmul`] per target. When every target has int8 kernels
    /// (the Q4_K / Q6_K / Q8_0 mixes real models carry), `x` is
    /// quantized once and all of their rows run under one rayon fan-out;
    /// otherwise the per-weight calls.
    pub fn matmul_many(targets: &mut [MatmulTarget<'_>], n_in: usize, x: &[f32]) {
        match Self::q8_targets(targets, n_in) {
            Some(mut t) => matmul_q8act_many(x, n_in, &mut t),
            None => {
                for t in targets.iter_mut() {
                    t.weight
                        .matmul_at_batched(t.byte_offset, t.n_out, n_in, x, t.out, 1);
                }
            }
        }
    }

    /// [`Weight::matmul_many`] over `batch` input rows (`x` is
    /// `[batch, n_in]`, each `out` `[batch, n_out]`): one activation
    /// panel and one fan-out for every target, or the per-weight
    /// [`Weight::matmul_batched`] calls.
    pub fn matmul_many_batched(
        targets: &mut [MatmulTarget<'_>],
        n_in: usize,
        x: &[f32],
        batch: usize,
    ) {
        match Self::q8_targets(targets, n_in) {
            Some(mut t) => matmul_q8act_many_batched(x, n_in, batch, &mut t),
            None => {
                for t in targets.iter_mut() {
                    t.weight
                        .matmul_at_batched(t.byte_offset, t.n_out, n_in, x, t.out, batch);
                }
            }
        }
    }

    /// The targets as the fused driver's, when every one has int8 kernels.
    fn q8_targets<'a>(
        targets: &'a mut [MatmulTarget<'_>],
        n_in: usize,
    ) -> Option<Vec<Q8Target<'a>>> {
        if targets.iter().any(|t| t.weight.int8_at(0, 0, 0).is_none()) {
            return None;
        }
        Some(
            targets
                .iter_mut()
                .map(|t| {
                    let (kind, bytes) = t
                        .weight
                        .int8_at(t.byte_offset, t.n_out, n_in)
                        .expect("checked above");
                    Q8Target {
                        kind,
                        bytes,
                        n_out: t.n_out,
                        out: &mut *t.out,
                    }
                })
                .collect(),
        )
    }

    /// Batched matmul: `out[b, :] = self @ x[b, :]` for `b in 0..batch`.
    /// `x` is `[batch, n_in]` row-major; `out` is `[batch, n_out]`
    /// row-major. Dispatches to the kind-specific batched kernel from
    /// `aalpaca-quant` / `aalpaca-tensor`. Drives the continuous-batching
    /// scheduler's forward-pass projections (Q/K/V/output/FFN/LM-head).
    pub fn matmul_batched(
        &self,
        n_out: usize,
        n_in: usize,
        x: &[f32],
        out: &mut [f32],
        batch: usize,
    ) {
        match self {
            Weight::F32(w) => {
                aalpaca_tensor::ops::matmul_f32_batched(w, n_out, n_in, x, out, batch)
            }
            Weight::Q8_0(b) => matmul_q8_0_f32_batched(b, n_out, n_in, x, out, batch),
            Weight::Q3_K(b) => matmul_q3_k_f32_batched(b, n_out, n_in, x, out, batch),
            Weight::Q4_K(b) => matmul_q4_k_f32_batched(b, n_out, n_in, x, out, batch),
            Weight::Q5_K(b) => matmul_q5_k_f32_batched(b, n_out, n_in, x, out, batch),
            Weight::Q6_K(b) => matmul_q6_k_f32_batched(b, n_out, n_in, x, out, batch),
        }
    }

    /// `out = self @ x` (matrix-vector multiply).
    pub fn matmul(&self, n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
        match self {
            Weight::F32(w) => aalpaca_tensor::ops::matmul_f32(w, n_out, n_in, x, out),
            Weight::Q8_0(b) => matmul_q8_0_f32(b, n_out, n_in, x, out),
            Weight::Q3_K(b) => matmul_q3_k_f32(b, n_out, n_in, x, out),
            Weight::Q4_K(b) => matmul_q4_k_f32(b, n_out, n_in, x, out),
            Weight::Q5_K(b) => matmul_q5_k_f32(b, n_out, n_in, x, out),
            Weight::Q6_K(b) => matmul_q6_k_f32(b, n_out, n_in, x, out),
        }
    }

    /// Bytes occupied by one `[n_out, n_in]` matrix of this kind — the
    /// stride between consecutive experts in a stacked expert tensor.
    pub fn matrix_bytes(&self, n_out: usize, n_in: usize) -> usize {
        match self {
            Weight::F32(_) => n_out * n_in * 4,
            Weight::Q8_0(_) => n_out * (n_in / 32) * 34,
            Weight::Q3_K(_) => n_out * (n_in / 256) * 110,
            Weight::Q4_K(_) => n_out * (n_in / 256) * 144,
            Weight::Q5_K(_) => n_out * (n_in / 256) * 176,
            Weight::Q6_K(_) => n_out * (n_in / 256) * 210,
        }
    }

    /// `out = M @ x` for the `[n_out, n_in]` matrix starting `byte_offset`
    /// bytes into this tensor — how one expert of a stacked expert tensor
    /// is addressed.
    pub fn matmul_at(
        &self,
        byte_offset: usize,
        n_out: usize,
        n_in: usize,
        x: &[f32],
        out: &mut [f32],
    ) {
        let len = self.matrix_bytes(n_out, n_in);
        match self {
            Weight::F32(w) => {
                let start = byte_offset / 4;
                aalpaca_tensor::ops::matmul_f32(
                    &w[start..start + n_out * n_in],
                    n_out,
                    n_in,
                    x,
                    out,
                )
            }
            Weight::Q8_0(b) => {
                matmul_q8_0_f32(&b[byte_offset..byte_offset + len], n_out, n_in, x, out)
            }
            Weight::Q3_K(b) => {
                matmul_q3_k_f32(&b[byte_offset..byte_offset + len], n_out, n_in, x, out)
            }
            Weight::Q4_K(b) => {
                matmul_q4_k_f32(&b[byte_offset..byte_offset + len], n_out, n_in, x, out)
            }
            Weight::Q5_K(b) => {
                matmul_q5_k_f32(&b[byte_offset..byte_offset + len], n_out, n_in, x, out)
            }
            Weight::Q6_K(b) => {
                matmul_q6_k_f32(&b[byte_offset..byte_offset + len], n_out, n_in, x, out)
            }
        }
    }

    /// [`Weight::matmul_at`] over `batch` input rows (`x` is `[batch,
    /// n_in]`, `out` `[batch, n_out]`): [`Weight::matmul_batched`] on
    /// the matrix `byte_offset` bytes into this tensor, so one expert of a
    /// stacked expert tensor runs through the same batched kernels as a
    /// dense weight (for which offset 0 is `matmul_batched` itself).
    pub fn matmul_at_batched(
        &self,
        byte_offset: usize,
        n_out: usize,
        n_in: usize,
        x: &[f32],
        out: &mut [f32],
        batch: usize,
    ) {
        let b = self.raw_at(byte_offset, n_out, n_in);
        match self {
            Weight::F32(w) => {
                let start = byte_offset / 4;
                aalpaca_tensor::ops::matmul_f32_batched(
                    &w[start..start + n_out * n_in],
                    n_out,
                    n_in,
                    x,
                    out,
                    batch,
                )
            }
            Weight::Q8_0(_) => matmul_q8_0_f32_batched(b, n_out, n_in, x, out, batch),
            Weight::Q3_K(_) => matmul_q3_k_f32_batched(b, n_out, n_in, x, out, batch),
            Weight::Q4_K(_) => matmul_q4_k_f32_batched(b, n_out, n_in, x, out, batch),
            Weight::Q5_K(_) => matmul_q5_k_f32_batched(b, n_out, n_in, x, out, batch),
            Weight::Q6_K(_) => matmul_q6_k_f32_batched(b, n_out, n_in, x, out, batch),
        }
    }

    /// Read one row of length `row_len` into `dst`. Used for the input
    /// embedding lookup.
    pub fn lookup_row(
        &self,
        row_idx: usize,
        row_len: usize,
        dst: &mut [f32],
    ) -> Result<(), EngineError> {
        debug_assert_eq!(dst.len(), row_len);
        match self {
            Weight::F32(w) => {
                let start = row_idx * row_len;
                let end = start + row_len;
                if end > w.len() {
                    return Err(EngineError::MalformedWeights(format!(
                        "F32 lookup row {row_idx} exceeds buffer length"
                    )));
                }
                dst.copy_from_slice(&w[start..end]);
                Ok(())
            }
            Weight::Q8_0(b) => {
                if row_len % 32 != 0 {
                    return Err(EngineError::MalformedWeights(format!(
                        "Q8_0 row_len {row_len} not a multiple of 32"
                    )));
                }
                let bytes_per_row = (row_len / 32) * 34;
                let (start, end) = (row_idx * bytes_per_row, (row_idx + 1) * bytes_per_row);
                if end > b.len() {
                    return Err(EngineError::MalformedWeights(format!(
                        "Q8_0 lookup row {row_idx} exceeds buffer length"
                    )));
                }
                q8_0::dequantize(&b[start..end], dst);
                Ok(())
            }
            Weight::Q3_K(b) => {
                if row_len % 256 != 0 {
                    return Err(EngineError::MalformedWeights(format!(
                        "Q3_K row_len {row_len} not a multiple of 256"
                    )));
                }
                let bytes_per_row = (row_len / 256) * 110;
                let (start, end) = (row_idx * bytes_per_row, (row_idx + 1) * bytes_per_row);
                if end > b.len() {
                    return Err(EngineError::MalformedWeights(format!(
                        "Q3_K lookup row {row_idx} exceeds buffer length"
                    )));
                }
                q3_k::dequantize(&b[start..end], dst);
                Ok(())
            }
            Weight::Q4_K(b) => {
                if row_len % 256 != 0 {
                    return Err(EngineError::MalformedWeights(format!(
                        "Q4_K row_len {row_len} not a multiple of 256"
                    )));
                }
                let bytes_per_row = (row_len / 256) * 144;
                let (start, end) = (row_idx * bytes_per_row, (row_idx + 1) * bytes_per_row);
                if end > b.len() {
                    return Err(EngineError::MalformedWeights(format!(
                        "Q4_K lookup row {row_idx} exceeds buffer length"
                    )));
                }
                q4_k::dequantize(&b[start..end], dst);
                Ok(())
            }
            Weight::Q5_K(b) => {
                if row_len % 256 != 0 {
                    return Err(EngineError::MalformedWeights(format!(
                        "Q5_K row_len {row_len} not a multiple of 256"
                    )));
                }
                let bytes_per_row = (row_len / 256) * 176;
                let (start, end) = (row_idx * bytes_per_row, (row_idx + 1) * bytes_per_row);
                if end > b.len() {
                    return Err(EngineError::MalformedWeights(format!(
                        "Q5_K lookup row {row_idx} exceeds buffer length"
                    )));
                }
                q5_k::dequantize(&b[start..end], dst);
                Ok(())
            }
            Weight::Q6_K(b) => {
                if row_len % 256 != 0 {
                    return Err(EngineError::MalformedWeights(format!(
                        "Q6_K row_len {row_len} not a multiple of 256"
                    )));
                }
                let bytes_per_row = (row_len / 256) * 210;
                let (start, end) = (row_idx * bytes_per_row, (row_idx + 1) * bytes_per_row);
                if end > b.len() {
                    return Err(EngineError::MalformedWeights(format!(
                        "Q6_K lookup row {row_idx} exceeds buffer length"
                    )));
                }
                q6_k::dequantize(&b[start..end], dst);
                Ok(())
            }
        }
    }
}

pub struct LlamaWeights {
    pub token_embd: Arc<Weight>,
    pub output_norm: Vec<f32>,
    /// Same `Arc` as `token_embd` when the LM head is tied.
    pub output: Arc<Weight>,
    pub layers: Vec<LayerWeights>,
    pub tied_lm_head: bool,
}

pub struct LayerWeights {
    pub attn_norm: Vec<f32>,
    pub attn_q: Weight,
    pub attn_k: Weight,
    pub attn_v: Weight,
    pub attn_output: Weight,
    pub ffn_norm: Vec<f32>,
    pub ffn_gate: Weight,
    pub ffn_up: Weight,
    pub ffn_down: Weight,
    /// Gemma 2: extra RMSNorm applied between attention output and the
    /// residual add. None on other architectures.
    pub post_attn_norm: Option<Vec<f32>>,
    /// Gemma 2: extra RMSNorm applied between FFN-down and the residual add.
    pub post_ffn_norm: Option<Vec<f32>>,
    /// Qwen 3: per-head RMSNorm weights (length `head_dim`) for Q and K.
    pub attn_q_norm: Option<Vec<f32>>,
    pub attn_k_norm: Option<Vec<f32>>,
    /// Routed experts. When set, `ffn_gate` / `ffn_up` / `ffn_down` are
    /// empty placeholders and the FFN goes through [`MoeWeights`].
    pub moe: Option<MoeWeights>,
    /// Gemma 4: the scalar the residual stream is multiplied by at the
    /// end of the layer (`blk.{i}.layer_output_scale.weight`).
    pub layer_output_scale: Option<f32>,
}

/// Mixture-of-experts FFN weights: a router plus three stacked expert
/// tensors, each `[n_expert][rows][cols]` with every expert's slab
/// contiguous, so expert `e` is a byte offset of `e * matrix_bytes`.
pub struct MoeWeights {
    /// `[n_expert, n_embd]`, F32 in every GGUF seen so far.
    pub router: Weight,
    pub gate_exps: Weight,
    pub up_exps: Weight,
    pub down_exps: Weight,
    pub n_expert: usize,
    pub n_used: usize,
    pub ffn_expert: usize,
}

impl LlamaWeights {
    pub fn load(gguf: Arc<GgufFile>, cfg: &LlamaConfig) -> Result<Self, EngineError> {
        let token_embd = Arc::new(load_matmul_weight(
            &gguf,
            "token_embd.weight",
            &[cfg.n_embd, cfg.vocab_size],
        )?);
        let output_norm = load_f32_vec(&gguf, "output_norm.weight", &[cfg.n_embd])?;

        let (output, tied_lm_head) = match gguf.tensor("output.weight") {
            Some(_) => (
                Arc::new(load_matmul_weight(
                    &gguf,
                    "output.weight",
                    &[cfg.n_embd, cfg.vocab_size],
                )?),
                false,
            ),
            None => (token_embd.clone(), true),
        };

        let mut layers = Vec::with_capacity(cfg.n_layers);
        for i in 0..cfg.n_layers {
            let attn_norm = load_f32_vec(&gguf, &name(i, "attn_norm.weight"), &[cfg.n_embd])?;

            // Attention projections. Phi-3 keeps Q/K/V fused in one tensor;
            // split them after eager F32 dequant.
            // Per-layer widths (Gemma 4 mixes two); every other
            // architecture has the same geometry on every layer.
            let geom = cfg.layer(i);
            let (q_dim, kv_dim) = (cfg.layer_q_dim(i), geom.kv_dim());
            let (attn_q, attn_k, attn_v) = if cfg.arch_flags.fused_qkv {
                load_fused_qkv(&gguf, &name(i, "attn_qkv.weight"), cfg)?
            } else {
                let q = load_matmul_weight(&gguf, &name(i, "attn_q.weight"), &[cfg.n_embd, q_dim])?;
                let k =
                    load_matmul_weight(&gguf, &name(i, "attn_k.weight"), &[cfg.n_embd, kv_dim])?;
                // A layer whose V is its raw K projection (Gemma 4 global
                // layers) has no `attn_v`; the slot stays an empty
                // placeholder, never read.
                let v = if geom.v_from_k {
                    Weight::F32(Vec::new())
                } else {
                    load_matmul_weight(&gguf, &name(i, "attn_v.weight"), &[cfg.n_embd, kv_dim])?
                };
                (q, k, v)
            };

            let attn_output =
                load_matmul_weight(&gguf, &name(i, "attn_output.weight"), &[q_dim, cfg.n_embd])?;
            let (attn_q_norm, attn_k_norm) = if cfg.arch_flags.qk_norm {
                (
                    Some(load_f32_vec(
                        &gguf,
                        &name(i, "attn_q_norm.weight"),
                        &[geom.head_dim],
                    )?),
                    Some(load_f32_vec(
                        &gguf,
                        &name(i, "attn_k_norm.weight"),
                        &[geom.head_dim],
                    )?),
                )
            } else {
                (None, None)
            };
            let layer_output_scale = if cfg.arch_flags.layer_output_scale {
                load_layer_output_scale(&gguf, i)?
            } else {
                None
            };
            let ffn_norm = load_f32_vec(&gguf, &name(i, "ffn_norm.weight"), &[cfg.n_embd])?;

            // Routed experts: the dense FFN tensors don't exist; load the
            // router and the stacked expert tensors and leave empty
            // placeholders in the dense slots (never read when `moe` is set).
            let moe = match cfg.arch_flags.moe {
                Some(m) => Some(MoeWeights {
                    router: load_matmul_weight(
                        &gguf,
                        &name(i, "ffn_gate_inp.weight"),
                        &[cfg.n_embd, m.n_expert],
                    )?,
                    gate_exps: load_matmul_weight(
                        &gguf,
                        &name(i, "ffn_gate_exps.weight"),
                        &[cfg.n_embd, m.ffn_expert, m.n_expert],
                    )?,
                    up_exps: load_matmul_weight(
                        &gguf,
                        &name(i, "ffn_up_exps.weight"),
                        &[cfg.n_embd, m.ffn_expert, m.n_expert],
                    )?,
                    down_exps: load_matmul_weight(
                        &gguf,
                        &name(i, "ffn_down_exps.weight"),
                        &[m.ffn_expert, cfg.n_embd, m.n_expert],
                    )?,
                    n_expert: m.n_expert,
                    n_used: m.n_used,
                    ffn_expert: m.ffn_expert,
                }),
                None => None,
            };
            // FFN gate+up. Phi-3 keeps them fused in a single `ffn_up.weight`
            // of width 2*ffn_size, gate half first.
            let (ffn_gate, ffn_up) = if moe.is_some() {
                (Weight::F32(Vec::new()), Weight::F32(Vec::new()))
            } else if cfg.arch_flags.fused_gate_up {
                load_fused_gate_up(&gguf, &name(i, "ffn_up.weight"), cfg)?
            } else {
                let gate = load_matmul_weight(
                    &gguf,
                    &name(i, "ffn_gate.weight"),
                    &[cfg.n_embd, cfg.ffn_size],
                )?;
                let up = load_matmul_weight(
                    &gguf,
                    &name(i, "ffn_up.weight"),
                    &[cfg.n_embd, cfg.ffn_size],
                )?;
                (gate, up)
            };

            let ffn_down = if moe.is_some() {
                Weight::F32(Vec::new())
            } else {
                load_matmul_weight(
                    &gguf,
                    &name(i, "ffn_down.weight"),
                    &[cfg.ffn_size, cfg.n_embd],
                )?
            };

            let post_attn_norm = if cfg.arch_flags.post_attn_norm {
                Some(load_f32_vec(
                    &gguf,
                    &name(i, "post_attention_norm.weight"),
                    &[cfg.n_embd],
                )?)
            } else {
                None
            };
            let post_ffn_norm = if cfg.arch_flags.post_ffn_norm {
                Some(load_f32_vec(
                    &gguf,
                    &post_ffn_norm_name(&gguf, i),
                    &[cfg.n_embd],
                )?)
            } else {
                None
            };

            layers.push(LayerWeights {
                attn_norm,
                attn_q,
                attn_k,
                attn_v,
                attn_output,
                ffn_norm,
                ffn_gate,
                ffn_up,
                ffn_down,
                post_attn_norm,
                post_ffn_norm,
                attn_q_norm,
                attn_k_norm,
                moe,
                layer_output_scale,
            });
        }

        drop(gguf);

        Ok(LlamaWeights {
            token_embd,
            output_norm,
            output,
            layers,
            tied_lm_head,
        })
    }
}

fn name(layer: usize, suffix: &str) -> String {
    format!("blk.{layer}.{suffix}")
}

/// The post-FFN norm's tensor: `post_ffw_norm` is ggml's name (llama.cpp's
/// `LLM_TENSOR_FFN_POST_NORM`, what Gemma 2/3/4 GGUFs carry);
/// `post_ffn_norm` is the name this loader used first and still accepts.
pub(crate) fn post_ffn_norm_name(gguf: &GgufFile, layer: usize) -> String {
    let ffw = name(layer, "post_ffw_norm.weight");
    if gguf.tensor(&ffw).is_some() {
        ffw
    } else {
        name(layer, "post_ffn_norm.weight")
    }
}

/// Gemma 4's per-layer output scalar, when the layer carries one (both
/// references treat the tensor as optional).
pub(crate) fn load_layer_output_scale(
    gguf: &GgufFile,
    layer: usize,
) -> Result<Option<f32>, EngineError> {
    let n = name(layer, "layer_output_scale.weight");
    if gguf.tensor(&n).is_none() {
        return Ok(None);
    }
    let v = load_f32_vec(gguf, &n, &[1])?;
    Ok(Some(v[0]))
}

/// Load a matmul tensor: quantized kinds are used in place in the mapped
/// file; F32/F16 are dequantized eagerly.
pub(crate) fn load_matmul_weight(
    gguf: &Arc<GgufFile>,
    name: &str,
    expected_dims: &[usize],
) -> Result<Weight, EngineError> {
    let info = check_tensor(gguf, name, expected_dims)?;
    let raw = || {
        Raw::mapped(
            gguf.clone(),
            gguf.tensor_file_offset(info),
            info.byte_len as usize,
        )
    };
    match info.kind {
        TensorKind::Q8_0 => Ok(Weight::Q8_0(raw())),
        TensorKind::Q3_K => Ok(Weight::Q3_K(raw())),
        TensorKind::Q4_K => Ok(Weight::Q4_K(raw())),
        TensorKind::Q5_K => Ok(Weight::Q5_K(raw())),
        TensorKind::Q6_K => Ok(Weight::Q6_K(raw())),
        TensorKind::F32 | TensorKind::F16 => {
            let src = gguf.tensor_data(info);
            let numel: usize = info.dims.iter().map(|&d| d as usize).product();
            let mut buf = vec![0.0_f32; numel];
            dequantize(info.kind, src, &mut buf)?;
            Ok(Weight::F32(buf))
        }
        other => Err(EngineError::MalformedWeights(format!(
            "tensor {name} uses unsupported kind {other:?} \
             (supported: F32, F16, Q3_K JIT, Q4_K JIT, Q5_K JIT, Q6_K JIT, Q8_0 JIT)"
        ))),
    }
}

/// Load a fused `attn_qkv.weight` tensor and split it into three F32 buffers
/// (Q, K, V). Used for Phi-3 architecture. Eager dequant — costs more memory
/// than JIT but the fused tensor is concatenated along the output axis, so
/// splitting it after dequant is the simplest correct path.
fn load_fused_qkv(
    gguf: &GgufFile,
    name: &str,
    cfg: &LlamaConfig,
) -> Result<(Weight, Weight, Weight), EngineError> {
    let q_dim = cfg.q_proj_size();
    let kv_dim = cfg.kv_proj_size();
    let total = q_dim + 2 * kv_dim;
    let info = check_tensor(gguf, name, &[cfg.n_embd, total])?;
    let numel = cfg.n_embd * total;
    let src = gguf.tensor_data(info);
    let mut buf = vec![0.0_f32; numel];
    dequantize(info.kind, src, &mut buf)?;

    // GGUF stores `[n_embd, total]` with stride `n_embd` over the output
    // axis — element `(out, in)` lives at `out * n_embd + in`. Q occupies
    // `out ∈ [0, q_dim)`, K the next `kv_dim`, V the last `kv_dim`.
    let q_size = q_dim * cfg.n_embd;
    let k_size = kv_dim * cfg.n_embd;
    let v_size = kv_dim * cfg.n_embd;
    let mut q = vec![0.0_f32; q_size];
    let mut k = vec![0.0_f32; k_size];
    let mut v = vec![0.0_f32; v_size];
    q.copy_from_slice(&buf[..q_size]);
    k.copy_from_slice(&buf[q_size..q_size + k_size]);
    v.copy_from_slice(&buf[q_size + k_size..q_size + k_size + v_size]);
    Ok((Weight::F32(q), Weight::F32(k), Weight::F32(v)))
}

/// Load a fused `ffn_up.weight` tensor and split it into gate + up F32
/// buffers. Used for Phi-3.
fn load_fused_gate_up(
    gguf: &GgufFile,
    name: &str,
    cfg: &LlamaConfig,
) -> Result<(Weight, Weight), EngineError> {
    let info = check_tensor(gguf, name, &[cfg.n_embd, 2 * cfg.ffn_size])?;
    let numel = cfg.n_embd * 2 * cfg.ffn_size;
    let src = gguf.tensor_data(info);
    let mut buf = vec![0.0_f32; numel];
    dequantize(info.kind, src, &mut buf)?;

    let half = cfg.ffn_size * cfg.n_embd;
    let mut gate = vec![0.0_f32; half];
    let mut up = vec![0.0_f32; half];
    gate.copy_from_slice(&buf[..half]);
    up.copy_from_slice(&buf[half..2 * half]);
    Ok((Weight::F32(gate), Weight::F32(up)))
}

/// Load an F32-typed tensor (norms, etc.) into a plain `Vec<f32>`. Reuses the
/// same dispatcher for kind handling so an F16 norm wouldn't blow up.
pub(crate) fn load_f32_vec(
    gguf: &GgufFile,
    name: &str,
    expected_dims: &[usize],
) -> Result<Vec<f32>, EngineError> {
    let info = check_tensor(gguf, name, expected_dims)?;
    let numel: usize = info.dims.iter().map(|&d| d as usize).product();
    let src = gguf.tensor_data(info);
    let mut buf = vec![0.0_f32; numel];
    dequantize(info.kind, src, &mut buf)?;
    Ok(buf)
}

fn check_tensor<'a>(
    gguf: &'a GgufFile,
    name: &str,
    expected_dims: &[usize],
) -> Result<&'a TensorInfo, EngineError> {
    let info = gguf
        .tensor(name)
        .ok_or_else(|| EngineError::MissingTensor(name.to_string()))?;
    if info.dims.len() != expected_dims.len() {
        return Err(EngineError::MalformedWeights(format!(
            "tensor {name}: expected rank {}, got dims {:?}",
            expected_dims.len(),
            info.dims
        )));
    }
    for (axis, (&got, &want)) in info.dims.iter().zip(expected_dims.iter()).enumerate() {
        if got as usize != want {
            return Err(EngineError::MalformedWeights(format!(
                "tensor {name} dim {axis}: expected {want}, got {got}"
            )));
        }
    }
    Ok(info)
}
