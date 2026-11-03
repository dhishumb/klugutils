//! Llama-family hyperparameter configuration.
//!
//! Loaded from GGUF metadata. The `general.architecture` value names the
//! metadata key prefix — `"llama"` for Llama 3.x, `"qwen2"` for Qwen 2.5,
//! `"mistral"` for Mistral, `"phi3"` for Phi-3.5, `"gemma2"` for Gemma 2,
//! `"qwen3"` / `"qwen3moe"` for Qwen 3 dense and mixture-of-experts,
//! `"gemma4"` for Gemma 4 (dense text tower), `"mistral3"` for Mistral's
//! Ministral 3 / Devstral Small 2 text tower (Llama-shaped, with YaRN
//! RoPE and Llama 4's attention temperature).
//! Architecture-specific quirks live in the [`ArchFlags`] sub-struct;
//! per-layer attention geometry (Gemma 4 mixes two head widths, two KV
//! head counts and two RoPE configurations) in [`LayerGeometry`].

use aalpaca_gguf::GgufFile;

use crate::EngineError;

/// Activation used inside the MLP gate path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MlpActivation {
    /// SiLU (a.k.a. swish): `x * sigmoid(x)`. Used by Llama / Qwen / Mistral / Phi-3.
    Silu,
    /// GELU (tanh approximation). Used by Gemma 2's GeGLU.
    GeluTanh,
}

/// Mixture-of-experts geometry (Qwen 3 MoE and friends).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoeConfig {
    pub n_expert: usize,
    pub n_used: usize,
    /// Per-expert FFN width (`expert_feed_forward_length`).
    pub ffn_expert: usize,
}

/// Llama 4's attention temperature, which Mistral 3 carries as
/// `attention.temperature_scale`: the query at position `pos` is scaled
/// by `1 + beta * ln(1 + floor(pos / floor))` after RoPE (Hugging Face's
/// `get_llama_4_attn_scale` with `llama_4_scaling_beta` and
/// `original_max_position_embeddings`). Exactly 1 below `floor`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AttnTemp {
    pub beta: f32,
    pub floor: usize,
}

impl AttnTemp {
    /// The factor on the query row at `pos`.
    pub fn q_scale(&self, pos: usize) -> f32 {
        let band = pos / self.floor;
        if band == 0 {
            1.0
        } else {
            1.0 + self.beta * ((band + 1) as f32).ln()
        }
    }

    /// The GPU paths' RoPE table (per position, `half` (cos, sin)
    /// pairs) with each position's pairs scaled by [`Self::q_scale`]:
    /// rotating Q through it applies the temperature in the same
    /// dispatch. Rows below `floor` are copied unchanged.
    pub fn scale_rope_table(&self, table: &[f32], half: usize) -> Vec<f32> {
        let mut out = table.to_vec();
        for (pos, row) in out.chunks_mut(2 * half).enumerate() {
            let s = self.q_scale(pos);
            if s != 1.0 {
                row.iter_mut().for_each(|x| *x *= s);
            }
        }
        out
    }
}

/// Architecture-specific flags. Default = vanilla Llama / Mistral.
#[derive(Debug, Clone)]
pub struct ArchFlags {
    /// QKV is one fused tensor `attn_qkv.weight` of width `n_embd + 2*kv_dim`
    /// (Phi-3.5) rather than three separate `attn_q/k/v.weight`.
    pub fused_qkv: bool,
    /// Gate+up share one fused tensor `ffn_up.weight` of width `2*ffn_size`
    /// (Phi-3.5) and the gate half comes first.
    pub fused_gate_up: bool,
    /// MLP activation.
    pub mlp_act: MlpActivation,
    /// Optional soft-cap applied to per-head attention scores before softmax:
    /// `cap * tanh(score / cap)`. Used by Gemma 2 (cap = 50.0).
    pub attn_logit_softcap: Option<f32>,
    /// Optional soft-cap applied to the final LM-head logits. Gemma 2 = 30.0.
    pub final_logit_softcap: Option<f32>,
    /// If true, add a `post_attention_norm` RMSNorm between the attention
    /// output projection and the residual add. Gemma 2.
    pub post_attn_norm: bool,
    /// If true, add a `post_ffn_norm` RMSNorm between the FFN down-projection
    /// and the residual add. Gemma 2.
    pub post_ffn_norm: bool,
    /// If true, multiply the input embedding by `sqrt(n_embd)` after lookup.
    /// Gemma 2.
    pub embedding_scale: bool,
    /// Sliding-window size (in tokens). When `Some(w)`, layers selected by
    /// [`is_sliding_layer`] attend only to the last `w` cached positions
    /// rather than the full history. Used by Gemma 2 (window = 4096) on
    /// alternating layers.
    pub sliding_window: Option<usize>,
    /// Stride for sliding-window layer assignment. Layer `i` uses sliding
    /// attention iff `i % sliding_layer_stride == 0`. Gemma 2 alternates
    /// (stride = 2 — even layers sliding, odd global).
    pub sliding_layer_stride: usize,
    /// Per-head RMSNorm on Q and K before RoPE (`attn_q_norm` /
    /// `attn_k_norm`, Qwen 3).
    pub qk_norm: bool,
    /// NeoX RoPE pairing (`k` with `k + head_dim/2`) instead of Llama's
    /// interleaved pairs. Qwen 2/3.
    pub rope_neox: bool,
    /// Routed experts replace the dense FFN when set.
    pub moe: Option<MoeConfig>,
    /// Unweighted per-head RMSNorm on V before it is cached (Gemma 4).
    pub v_norm: bool,
    /// Attention score scale; `None` is `1 / sqrt(head_dim)`. Gemma 4
    /// uses 1.0 (its per-head Q/K norms take the place of the scale).
    pub attn_scale: Option<f32>,
    /// Multiply the residual stream by the layer's scalar
    /// `blk.{i}.layer_output_scale.weight` at the end of every layer
    /// that carries one (Gemma 4).
    pub layer_output_scale: bool,
    /// Position-dependent query scale (Mistral 3); see [`AttnTemp`].
    pub attn_temp: Option<AttnTemp>,
}

impl ArchFlags {
    /// True when layer `i` should use the sliding-window attention path.
    pub fn is_sliding_layer(&self, i: usize) -> bool {
        if self.sliding_window.is_none() || self.sliding_layer_stride == 0 {
            return false;
        }
        i % self.sliding_layer_stride == 0
    }
}

impl Default for ArchFlags {
    fn default() -> Self {
        Self {
            fused_qkv: false,
            fused_gate_up: false,
            mlp_act: MlpActivation::Silu,
            attn_logit_softcap: None,
            final_logit_softcap: None,
            post_attn_norm: false,
            post_ffn_norm: false,
            embedding_scale: false,
            sliding_window: None,
            sliding_layer_stride: 0,
            qk_norm: false,
            rope_neox: false,
            moe: None,
            v_norm: false,
            attn_scale: None,
            layer_output_scale: false,
            attn_temp: None,
        }
    }
}

/// Attention geometry of one layer. Every architecture but Gemma 4 has
/// the same geometry on every layer, filled from the scalar fields of
/// [`LlamaConfig`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerGeometry {
    pub head_dim: usize,
    pub n_kv_heads: usize,
    /// Attends only the last `arch_flags.sliding_window` positions.
    pub sliding: bool,
    pub rope_dim: usize,
    pub rope_theta: f32,
    /// Whether `LlamaConfig::rope_freq_factors` divide this layer's RoPE
    /// frequencies (Gemma 4: global layers only).
    pub rope_factors: bool,
    /// The layer has no `attn_v`: V is the raw K projection, before the
    /// K norm and RoPE (Gemma 4 global layers).
    pub v_from_k: bool,
}

impl LayerGeometry {
    /// Width of this layer's K (and V) row: `n_kv_heads * head_dim`.
    pub fn kv_dim(&self) -> usize {
        self.n_kv_heads * self.head_dim
    }
}

/// Static hyperparameters describing a Llama-family transformer.
#[derive(Debug, Clone)]
pub struct LlamaConfig {
    pub architecture: String,
    pub n_embd: usize,
    pub n_layers: usize,
    pub n_heads: usize,
    pub n_kv_heads: usize,
    pub head_dim: usize,
    pub ffn_size: usize,
    pub vocab_size: usize,
    pub context_length: usize,
    pub rms_eps: f32,
    pub rope_theta: f32,
    pub rope_dim: usize,
    /// Per-pair RoPE frequency divisors from the `rope_freqs.weight`
    /// tensor (Llama 3.1 / 3.2 long-context scaling), `rope_dim / 2`
    /// long: pair `k` rotates by `pos * theta_k / factors[k]`, as
    /// llama.cpp's `freq_factors`. `None` (no tensor) is the plain
    /// rotation.
    pub rope_freq_factors: Option<Vec<f32>>,
    pub arch_flags: ArchFlags,
    /// Per-layer attention geometry, `n_layers` long when set. Empty
    /// means every layer takes the scalar fields above (what hand-built
    /// test configs do); [`LlamaConfig::layer`] resolves either way.
    pub layer_geometry: Vec<LayerGeometry>,
}

impl LlamaConfig {
    /// Read the architecture prefix and pull hyperparameters from GGUF
    /// metadata. Supported: the architectures in the module doc; all
    /// share the same metadata-key shape under their own prefix, plus a
    /// small set of architecture flags.
    pub fn from_gguf(gguf: &GgufFile) -> Result<Self, EngineError> {
        let arch = gguf
            .architecture()
            .ok_or(EngineError::MissingMetadata("general.architecture"))?
            .to_string();
        let arch_flags = match arch.as_str() {
            "llama" | "mistral" => ArchFlags::default(),
            "qwen2" => ArchFlags {
                rope_neox: true,
                ..ArchFlags::default()
            },
            "qwen3" => ArchFlags {
                rope_neox: true,
                qk_norm: true,
                ..ArchFlags::default()
            },
            "qwen3moe" => ArchFlags {
                rope_neox: true,
                qk_norm: true,
                moe: Some(MoeConfig {
                    n_expert: gguf
                        .metadata_u32("qwen3moe.expert_count")
                        .ok_or(EngineError::MissingMetadata("qwen3moe.expert_count"))?
                        as usize,
                    n_used: gguf
                        .metadata_u32("qwen3moe.expert_used_count")
                        .ok_or(EngineError::MissingMetadata("qwen3moe.expert_used_count"))?
                        as usize,
                    ffn_expert: gguf
                        .metadata_u32("qwen3moe.expert_feed_forward_length")
                        .ok_or(EngineError::MissingMetadata(
                            "qwen3moe.expert_feed_forward_length",
                        ))? as usize,
                }),
                ..ArchFlags::default()
            },
            "phi3" => ArchFlags {
                fused_qkv: true,
                fused_gate_up: true,
                ..ArchFlags::default()
            },
            "gemma2" => ArchFlags {
                mlp_act: MlpActivation::GeluTanh,
                attn_logit_softcap: Some(50.0),
                final_logit_softcap: Some(30.0),
                post_attn_norm: true,
                post_ffn_norm: true,
                embedding_scale: true,
                sliding_window: Some(4096),
                sliding_layer_stride: 2,
                ..ArchFlags::default()
            },
            "gemma4" => gemma4_flags(gguf)?,
            "mistral3" => ArchFlags {
                attn_temp: mistral3_attn_temp(gguf)?,
                ..ArchFlags::default()
            },
            _ => return Err(EngineError::UnsupportedArchitecture(arch)),
        };

        let p = |k: &str| format!("{arch}.{k}");
        let must_u32 = |key: String| -> Result<u32, EngineError> {
            let owned = key.clone();
            gguf.metadata_u32(&key)
                .ok_or(EngineError::MissingMetadataOwned(owned))
        };
        let must_f32 =
            |key: String, default: f32| -> f32 { gguf.metadata_f32(&key).unwrap_or(default) };

        let n_embd = must_u32(p("embedding_length"))? as usize;
        let n_layers = must_u32(p("block_count"))? as usize;
        let n_heads = must_u32(p("attention.head_count"))? as usize;
        // Many older Llama-style configs omit head_count_kv (= n_heads).
        let n_kv_heads = gguf
            .metadata_u32(&p("attention.head_count_kv"))
            .map(|v| v as usize)
            .unwrap_or(n_heads);
        let ffn_size = must_u32(p("feed_forward_length"))? as usize;
        let context_length = must_u32(p("context_length"))? as usize;

        // Qwen 3 sets `attention.key_length` (128) independently of
        // n_embd / n_heads; older configs omit it and imply the ratio.
        let head_dim = match gguf.metadata_u32(&p("attention.key_length")) {
            Some(k) => k as usize,
            None => {
                if n_embd % n_heads != 0 {
                    return Err(EngineError::MalformedConfig(format!(
                        "n_embd {n_embd} not divisible by n_heads {n_heads}"
                    )));
                }
                n_embd / n_heads
            }
        };
        let rope_dim = gguf
            .metadata_u32(&p("rope.dimension_count"))
            .map(|v| v as usize)
            .unwrap_or(head_dim);

        let rms_eps = must_f32(p("attention.layer_norm_rms_epsilon"), 1e-5);
        let rope_theta = must_f32(p("rope.freq_base"), 10_000.0);
        let mut rope_freq_factors = load_rope_freq_factors(gguf, rope_dim)?;
        let mut arch_flags = arch_flags;
        if arch == "mistral3" {
            if let Some(yarn) = Yarn::from_gguf(gguf, &arch)? {
                if rope_freq_factors.is_some() {
                    return Err(EngineError::MalformedConfig(
                        "both rope_freqs.weight and YaRN scaling declared".into(),
                    ));
                }
                rope_freq_factors = Some(yarn.freq_factors(rope_dim, rope_theta));
                // The magnitude scale on cos / sin multiplies Q and K
                // alike, so it is the score scale squared. Mistral's
                // configs give 1 (no change); fold anything else in.
                let af = yarn.attention_factor();
                if af != 1.0 {
                    arch_flags.attn_scale = Some(af * af / (head_dim as f32).sqrt());
                }
            }
        }

        // Vocab size: prefer the explicit key, else fall back to the tokens
        // array length when the tokenizer is also loaded later.
        let vocab_size = gguf
            .metadata_u32(&p("vocab_size"))
            .map(|v| v as usize)
            .or_else(|| {
                gguf.metadata("tokenizer.ggml.tokens")
                    .and_then(|v| v.as_array())
                    .map(|a| a.items.len())
            })
            .ok_or_else(|| EngineError::MissingMetadataOwned(p("vocab_size")))?;

        let mut cfg = LlamaConfig {
            architecture: arch,
            n_embd,
            n_layers,
            n_heads,
            n_kv_heads,
            head_dim,
            ffn_size,
            vocab_size,
            context_length,
            rms_eps,
            rope_theta,
            rope_dim,
            rope_freq_factors,
            arch_flags,
            layer_geometry: Vec::new(),
        };
        cfg.layer_geometry = if cfg.architecture == "gemma4" {
            gemma4_geometry(gguf, &cfg)?
        } else {
            (0..n_layers).map(|i| cfg.uniform_layer(i)).collect()
        };
        if cfg.architecture == "gemma4" {
            // The scalar fields describe the global layers (what
            // `key_length`, `rope.*` and the first global entry of
            // `head_count_kv` say); per-layer code reads `layer(i)`.
            if let Some(g) = cfg.layer_geometry.iter().find(|g| !g.sliding) {
                cfg.n_kv_heads = g.n_kv_heads;
            }
        }
        Ok(cfg)
    }

    /// The geometry every layer has when `layer_geometry` is empty.
    fn uniform_layer(&self, i: usize) -> LayerGeometry {
        LayerGeometry {
            head_dim: self.head_dim,
            n_kv_heads: self.n_kv_heads,
            sliding: self.arch_flags.is_sliding_layer(i),
            rope_dim: self.rope_dim,
            rope_theta: self.rope_theta,
            rope_factors: self.rope_freq_factors.is_some(),
            v_from_k: false,
        }
    }

    /// Attention geometry of layer `i`.
    pub fn layer(&self, i: usize) -> LayerGeometry {
        match self.layer_geometry.get(i) {
            Some(g) => *g,
            None => self.uniform_layer(i),
        }
    }

    /// The RoPE frequency divisors layer `i` applies, if any.
    pub fn layer_rope_factors(&self, i: usize) -> Option<&[f32]> {
        if self.layer(i).rope_factors {
            self.rope_freq_factors()
        } else {
            None
        }
    }

    /// Q width of layer `i`: `n_heads * head_dim(i)`.
    pub fn layer_q_dim(&self, i: usize) -> usize {
        self.n_heads * self.layer(i).head_dim
    }

    /// K/V row width of layer `i`.
    pub fn layer_kv_dim(&self, i: usize) -> usize {
        self.layer(i).kv_dim()
    }

    /// The widest head over all layers.
    pub fn max_head_dim(&self) -> usize {
        (0..self.n_layers)
            .map(|i| self.layer(i).head_dim)
            .max()
            .unwrap_or(self.head_dim)
    }

    /// The widest Q projection over all layers (sizes Q / attention scratch).
    pub fn max_q_dim(&self) -> usize {
        self.n_heads * self.max_head_dim()
    }

    /// The widest K/V row over all layers.
    pub fn max_kv_dim(&self) -> usize {
        (0..self.n_layers)
            .map(|i| self.layer_kv_dim(i))
            .max()
            .unwrap_or_else(|| self.kv_proj_size())
    }

    /// Attention score scale of the architecture.
    pub fn attn_scale(&self, head_dim: usize) -> f32 {
        self.arch_flags
            .attn_scale
            .unwrap_or_else(|| 1.0 / (head_dim as f32).sqrt())
    }

    /// The RoPE pair-frequency divisors, when the model carries them.
    pub fn rope_freq_factors(&self) -> Option<&[f32]> {
        self.rope_freq_factors.as_deref()
    }

    /// Element count of the K/V activation for one token: `n_kv_heads * head_dim`.
    pub fn kv_proj_size(&self) -> usize {
        self.n_kv_heads * self.head_dim
    }

    /// Element count of the Q activation for one token: `n_embd` (= n_heads * head_dim).
    /// Width of the Q projection: `n_heads * head_dim`, which is n_embd for
    /// Llama but not for Qwen 3 (64 heads × 128 = 8192 on a 5120-wide model).
    pub fn q_proj_size(&self) -> usize {
        self.n_heads * self.head_dim
    }

    /// Number of query heads that share each KV head under GQA.
    pub fn heads_per_kv(&self) -> usize {
        debug_assert_eq!(self.n_heads % self.n_kv_heads, 0);
        self.n_heads / self.n_kv_heads
    }
}

/// Mistral 3's attention temperature: `attention.temperature_scale` as
/// beta, the YaRN original context as the band width, no position offset
/// (llama.cpp's `src/models/mistral3.cpp` and `llm_graph_input_attn_temp`
/// read them the same way; Hugging Face's config names them
/// `llama_4_scaling_beta` and `original_max_position_embeddings`).
fn mistral3_attn_temp(gguf: &GgufFile) -> Result<Option<AttnTemp>, EngineError> {
    let beta = gguf
        .metadata_f32("mistral3.attention.temperature_scale")
        .unwrap_or(0.0);
    if beta == 0.0 {
        return Ok(None);
    }
    let floor = gguf
        .metadata_u32("mistral3.rope.scaling.original_context_length")
        .filter(|&n| n > 0)
        .ok_or(EngineError::MissingMetadata(
            "mistral3.rope.scaling.original_context_length",
        ))? as usize;
    Ok(Some(AttnTemp { beta, floor }))
}

/// YaRN RoPE scaling as a GGUF declares it (`rope.scaling.type =
/// "yarn"`), with Hugging Face's semantics (`_compute_yarn_parameters`):
/// every position rotates by per-pair frequencies that keep the original
/// rotation on the fast pairs, divide it by `factor` on the slow ones
/// and ramp linearly between, the ramp's ends from `beta_fast` /
/// `beta_slow` rotations over the original context. Static, so it is
/// exactly a set of RoPE frequency divisors, which every path already
/// applies.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Yarn {
    factor: f64,
    original_ctx: f64,
    beta_fast: f64,
    beta_slow: f64,
    /// `rope.scaling.yarn_log_multiplier`: llama.cpp's converter writes
    /// Hugging Face's `mscale_all_dim` here; 0 when absent.
    log_mul: f64,
    /// `rope.scaling.attn_factor`, a further factor on the magnitude; 1
    /// when absent.
    attn_factor: f64,
}

impl Yarn {
    fn from_gguf(gguf: &GgufFile, arch: &str) -> Result<Option<Self>, EngineError> {
        let key = |k: &str| format!("{arch}.rope.scaling.{k}");
        match gguf.metadata_str(&key("type")) {
            None | Some("none") => return Ok(None),
            Some("yarn") => {}
            Some(other) => {
                return Err(EngineError::UnsupportedArchitecture(format!(
                    "{arch} with rope scaling {other:?}"
                )));
            }
        }
        let factor = gguf.metadata_f32(&key("factor")).unwrap_or(1.0) as f64;
        if factor <= 1.0 {
            return Ok(None);
        }
        let original_ctx = gguf
            .metadata_u32(&key("original_context_length"))
            .filter(|&n| n > 0)
            .ok_or_else(|| EngineError::MissingMetadataOwned(key("original_context_length")))?
            as f64;
        let get = |k: &str, d: f32| gguf.metadata_f32(&key(k)).unwrap_or(d) as f64;
        Ok(Some(Yarn {
            factor,
            original_ctx,
            beta_fast: get("yarn_beta_fast", 32.0),
            beta_slow: get("yarn_beta_slow", 1.0),
            log_mul: get("yarn_log_multiplier", 0.0),
            attn_factor: get("attn_factor", 1.0),
        }))
    }

    /// Pair `k`'s divisor of `theta^(-2k/dim)`: 1 on the extrapolated
    /// (fast) pairs, `factor` on the interpolated (slow) ones.
    fn freq_factors(&self, rope_dim: usize, theta: f32) -> Vec<f32> {
        let dim = rope_dim as f64;
        let base = theta as f64;
        let corr = |rot: f64| {
            dim * (self.original_ctx / (rot * 2.0 * std::f64::consts::PI)).ln() / (2.0 * base.ln())
        };
        let low = corr(self.beta_fast).floor().max(0.0);
        let mut high = corr(self.beta_slow).ceil().min(dim - 1.0);
        if low == high {
            high += 0.001;
        }
        (0..rope_dim / 2)
            .map(|k| {
                let ramp = ((k as f64 - low) / (high - low)).clamp(0.0, 1.0);
                // Share of the original (extrapolated) frequency.
                let extrap = 1.0 - ramp;
                (self.factor / (1.0 - extrap + extrap * self.factor)) as f32
            })
            .collect()
    }

    /// The magnitude scale on cos / sin: `get_mscale(factor, mscale) /
    /// get_mscale(factor, mscale_all_dim)` with `mscale` taken as 1 (the
    /// GGUF does not carry it; Mistral 3's configs set both to 1, giving
    /// 1), or `get_mscale(factor)` without a log multiplier, times
    /// `attn_factor`: what llama.cpp's `llama_context` computes (net of
    /// the factor ggml's YaRN rope applies on its own).
    fn attention_factor(&self) -> f32 {
        let m = |mscale: f64| 0.1 * mscale * self.factor.ln() + 1.0;
        let af = if self.log_mul == 0.0 {
            m(1.0)
        } else {
            m(1.0) / m(self.log_mul)
        };
        (af * self.attn_factor) as f32
    }
}

/// The optional `rope_freqs.weight` tensor: `rope_dim / 2` divisors of
/// the RoPE pair frequencies. Absent on most models (Qwen, Mistral);
/// Llama 3.1 and 3.2 carry it.
fn load_rope_freq_factors(
    gguf: &GgufFile,
    rope_dim: usize,
) -> Result<Option<Vec<f32>>, EngineError> {
    let Some(info) = gguf.tensor("rope_freqs.weight") else {
        return Ok(None);
    };
    let numel: usize = info.dims.iter().map(|&d| d as usize).product();
    if numel != rope_dim / 2 {
        return Err(EngineError::MalformedConfig(format!(
            "rope_freqs.weight has {numel} elements, expected rope_dim / 2 = {}",
            rope_dim / 2
        )));
    }
    let mut factors = vec![0.0f32; numel];
    aalpaca_quant::dequantize(info.kind, gguf.tensor_data(info), &mut factors)?;
    if let Some(bad) = factors.iter().find(|f| !(f.is_finite() && **f > 0.0)) {
        return Err(EngineError::MalformedConfig(format!(
            "rope_freqs.weight holds a non-positive or non-finite factor {bad}"
        )));
    }
    Ok(Some(factors))
}

/// Gemma 4's architecture flags. Read from Ollama's `model/models/gemma4`
/// (the reference the conformance runs compare against) and checked
/// against llama.cpp's `src/models/gemma4.cpp`:
///
/// - embeddings scaled by `sqrt(n_embd)`; GELU-tanh gate/up/down; pre-
///   and post- norms around attention and the FFN; a per-layer scalar
///   on the residual stream at the end of every layer that has one;
/// - per-head RMSNorm on Q and K (weighted, the layer's head width) and
///   an unweighted one on V; NeoX RoPE; attention scale 1.0;
/// - no attention soft-cap (neither reference has one), the final
///   logits soft-capped by `final_logit_softcapping` (30);
/// - sliding layers: Ollama's cache masks a key when `pos_k < pos_q -
///   window`, so a query sees `window + 1` positions (llama.cpp and the
///   HF mask see `window`). Ollama wins: the engine's window counts the
///   positions attended, so it is `window + 1` here.
fn gemma4_flags(gguf: &GgufFile) -> Result<ArchFlags, EngineError> {
    let u = |k: &str| gguf.metadata_u32(&format!("gemma4.{k}"));
    if u("attention.shared_kv_layers").unwrap_or(0) > 0 {
        return Err(EngineError::UnsupportedArchitecture(
            "gemma4: shared-KV layers (the E2B / E4B models) are not supported".into(),
        ));
    }
    if u("embedding_length_per_layer_input").unwrap_or(0) > 0 {
        return Err(EngineError::UnsupportedArchitecture(
            "gemma4: per-layer input embeddings (the E2B / E4B models) are not supported".into(),
        ));
    }
    if u("expert_count").unwrap_or(0) > 0 {
        return Err(EngineError::UnsupportedArchitecture(
            "gemma4: the mixture-of-experts variant is not supported".into(),
        ));
    }
    let window = u("attention.sliding_window").ok_or(EngineError::MissingMetadata(
        "gemma4.attention.sliding_window",
    ))? as usize;
    let softcap = gguf
        .metadata_f32("gemma4.final_logit_softcapping")
        .filter(|c| *c > 0.0);
    Ok(ArchFlags {
        mlp_act: MlpActivation::GeluTanh,
        final_logit_softcap: softcap,
        post_attn_norm: true,
        post_ffn_norm: true,
        embedding_scale: true,
        sliding_window: Some(window + 1),
        qk_norm: true,
        rope_neox: true,
        v_norm: true,
        attn_scale: Some(1.0),
        layer_output_scale: true,
        ..ArchFlags::default()
    })
}

/// A metadata array of integers (`head_count_kv`) or booleans
/// (`sliding_window_pattern`), widened to `u64` / `bool`.
fn int_array(gguf: &GgufFile, key: &str) -> Option<Vec<u64>> {
    let a = gguf.metadata(key)?.as_array()?;
    a.items.iter().map(|v| v.as_u64()).collect()
}

fn bool_array(gguf: &GgufFile, key: &str) -> Option<Vec<bool>> {
    let a = gguf.metadata(key)?.as_array()?;
    a.items.iter().map(|v| v.as_bool()).collect()
}

/// Gemma 4's per-layer geometry: `sliding_window_pattern` picks the
/// layer kind; sliding layers take `key_length_swa` heads, the SWA RoPE
/// base and no frequency factors, global layers `key_length`,
/// `rope.dimension_count` / `freq_base` and the `rope_freqs` factors
/// (both references apply them to global layers only); KV head counts
/// come per layer from `head_count_kv`. A layer without `attn_v` takes
/// V from the raw K projection.
fn gemma4_geometry(gguf: &GgufFile, cfg: &LlamaConfig) -> Result<Vec<LayerGeometry>, EngineError> {
    let p = |k: &str| format!("gemma4.{k}");
    let n = cfg.n_layers;
    let pattern = bool_array(gguf, &p("attention.sliding_window_pattern")).ok_or(
        EngineError::MissingMetadata("gemma4.attention.sliding_window_pattern"),
    )?;
    let kv = match int_array(gguf, &p("attention.head_count_kv")) {
        Some(a) => a,
        None => vec![cfg.n_kv_heads as u64; n],
    };
    if pattern.len() != n || kv.len() != n {
        return Err(EngineError::MalformedConfig(format!(
            "gemma4: sliding_window_pattern ({}) and head_count_kv ({}) must have block_count ({n}) entries",
            pattern.len(),
            kv.len()
        )));
    }
    let u = |k: &str| gguf.metadata_u32(&p(k)).map(|v| v as usize);
    let hd_global = cfg.head_dim;
    let hd_swa = u("attention.key_length_swa").unwrap_or(hd_global);
    for (k, want) in [
        ("attention.value_length", hd_global),
        ("attention.value_length_swa", hd_swa),
    ] {
        if let Some(v) = u(k) {
            if v != want {
                return Err(EngineError::MalformedConfig(format!(
                    "gemma4: {k} {v} differs from the key length {want}"
                )));
            }
        }
    }
    let theta_swa = gguf
        .metadata_f32(&p("rope.freq_base_swa"))
        .unwrap_or(10_000.0);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let sliding = pattern[i];
        let n_kv_heads = kv[i] as usize;
        if n_kv_heads == 0 || cfg.n_heads % n_kv_heads != 0 {
            return Err(EngineError::MalformedConfig(format!(
                "gemma4: layer {i} has {n_kv_heads} KV heads for {} query heads",
                cfg.n_heads
            )));
        }
        let v_from_k = gguf.tensor(&format!("blk.{i}.attn_v.weight")).is_none();
        out.push(if sliding {
            LayerGeometry {
                head_dim: hd_swa,
                n_kv_heads,
                sliding: true,
                // Ollama rotates the whole local head (`ropeForLayer`).
                rope_dim: hd_swa,
                rope_theta: theta_swa,
                rope_factors: false,
                v_from_k,
            }
        } else {
            LayerGeometry {
                head_dim: hd_global,
                n_kv_heads,
                sliding: false,
                rope_dim: cfg.rope_dim,
                rope_theta: cfg.rope_theta,
                rope_factors: cfg.rope_freq_factors.is_some(),
                v_from_k,
            }
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A metadata-only Llama GGUF (head_dim 8, so 4 RoPE pairs), with
    /// `rope_freqs.weight` holding `factors` when given.
    fn llama_gguf(tag: &str, factors: Option<&[f32]>) -> GgufFile {
        fn put(buf: &mut Vec<u8>, s: &str) {
            buf.extend((s.len() as u64).to_le_bytes());
            buf.extend(s.as_bytes());
        }
        let u32s = [
            ("llama.embedding_length", 16u32),
            ("llama.block_count", 1),
            ("llama.attention.head_count", 2),
            ("llama.feed_forward_length", 32),
            ("llama.context_length", 64),
            ("llama.vocab_size", 8),
        ];
        let mut buf = b"GGUF".to_vec();
        buf.extend(3u32.to_le_bytes());
        buf.extend((factors.is_some() as u64).to_le_bytes()); // tensors
        buf.extend((u32s.len() as u64 + 2).to_le_bytes()); // metadata keys
        put(&mut buf, "general.architecture");
        buf.extend(8u32.to_le_bytes());
        put(&mut buf, "llama");
        for (k, v) in u32s {
            put(&mut buf, k);
            buf.extend(4u32.to_le_bytes());
            buf.extend(v.to_le_bytes());
        }
        put(&mut buf, "llama.rope.freq_base");
        buf.extend(6u32.to_le_bytes());
        buf.extend(500_000f32.to_le_bytes());
        if let Some(f) = factors {
            put(&mut buf, "rope_freqs.weight");
            buf.extend(1u32.to_le_bytes()); // rank
            buf.extend((f.len() as u64).to_le_bytes());
            buf.extend(0u32.to_le_bytes()); // F32
            buf.extend(0u64.to_le_bytes()); // offset
        }
        buf.resize(buf.len().next_multiple_of(32), 0);
        for v in factors.unwrap_or(&[]) {
            buf.extend(v.to_le_bytes());
        }
        let path = std::env::temp_dir().join(format!(
            "aalpaca-rope-freqs-{tag}-{}.gguf",
            std::process::id()
        ));
        std::fs::write(&path, buf).unwrap();
        let gguf = GgufFile::open(&path).unwrap();
        std::fs::remove_file(&path).ok();
        gguf
    }

    #[test]
    fn rope_freq_factors_load_from_the_tensor() {
        let f = [1.0f32, 1.25, 4.0, 8.0];
        let cfg = LlamaConfig::from_gguf(&llama_gguf("some", Some(&f))).unwrap();
        assert_eq!(cfg.rope_dim, 8);
        assert_eq!(cfg.rope_freq_factors(), Some(&f[..]));
    }

    #[test]
    fn rope_freq_factors_absent_without_the_tensor() {
        let cfg = LlamaConfig::from_gguf(&llama_gguf("none", None)).unwrap();
        assert_eq!(cfg.rope_freq_factors(), None);
        assert_eq!(cfg.rope_theta, 500_000.0);
    }

    /// A metadata-only `mistral3` GGUF with Devstral Small 2's geometry
    /// and rope keys (`extra` appended, `drop` left out).
    fn mistral3_gguf(tag: &str, drop: &[&str]) -> GgufFile {
        use aalpaca_gguf::{GgufValue as V, GgufWriter};
        let all: Vec<(&str, V)> = vec![
            ("general.architecture", V::String("mistral3".into())),
            ("mistral3.attention.head_count", V::U32(32)),
            ("mistral3.attention.head_count_kv", V::U32(8)),
            ("mistral3.attention.key_length", V::U32(128)),
            ("mistral3.attention.layer_norm_rms_epsilon", V::F32(1e-5)),
            ("mistral3.attention.temperature_scale", V::F32(0.1)),
            ("mistral3.block_count", V::U32(40)),
            ("mistral3.context_length", V::U32(393_216)),
            ("mistral3.embedding_length", V::U32(5120)),
            ("mistral3.feed_forward_length", V::U32(32768)),
            ("mistral3.rope.dimension_count", V::U32(128)),
            ("mistral3.rope.freq_base", V::F32(1e8)),
            ("mistral3.rope.scaling.factor", V::F32(48.0)),
            (
                "mistral3.rope.scaling.original_context_length",
                V::U32(8192),
            ),
            ("mistral3.rope.scaling.type", V::String("yarn".into())),
            ("mistral3.rope.scaling.yarn_beta_fast", V::F32(32.0)),
            ("mistral3.rope.scaling.yarn_beta_slow", V::F32(1.0)),
            ("mistral3.rope.scaling.yarn_log_multiplier", V::F32(1.0)),
            ("mistral3.vocab_size", V::U32(131_072)),
        ];
        let meta: Vec<(String, V)> = all
            .into_iter()
            .filter(|(k, _)| !drop.contains(k))
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        let buf = GgufWriter::begin(Vec::new(), &meta, Vec::new())
            .unwrap()
            .finish()
            .unwrap();
        let path = std::env::temp_dir().join(format!(
            "aalpaca-mistral3-{tag}-{}.gguf",
            std::process::id()
        ));
        std::fs::write(&path, buf).unwrap();
        let gguf = GgufFile::open(&path).unwrap();
        std::fs::remove_file(&path).ok();
        gguf
    }

    /// YaRN as divisors: with base 1e8 over an 8192-token original
    /// context, beta_fast 32 and beta_slow 1 put the ramp's ends at pairs
    /// 12 (floor 12.88) and 25 (ceil 24.92); pairs up to 12 keep the
    /// original frequency, from 25 on it is divided by 48, linear between
    /// in the frequency (Hugging Face's `inv_freq` blend).
    #[test]
    fn mistral3_yarn_becomes_rope_frequency_divisors() {
        let cfg = LlamaConfig::from_gguf(&mistral3_gguf("yarn", &[])).unwrap();
        assert_eq!(cfg.architecture, "mistral3");
        assert_eq!((cfg.head_dim, cfg.n_kv_heads, cfg.rope_dim), (128, 8, 128));
        assert!(!cfg.arch_flags.rope_neox);
        // Mistral's mscale == mscale_all_dim: no magnitude scale.
        assert_eq!(cfg.arch_flags.attn_scale, None);
        let f = cfg.rope_freq_factors().unwrap();
        assert_eq!(f.len(), 64);
        assert!(f[..=12].iter().all(|&x| x == 1.0), "{:?}", &f[..=12]);
        assert!(f[25..].iter().all(|&x| x == 48.0), "{:?}", &f[25..]);
        for k in 13..25 {
            let extrap = 1.0 - (k as f64 - 12.0) / 13.0;
            let want = 48.0 / (1.0 - extrap + extrap * 48.0);
            assert!((f[k] as f64 - want).abs() < 1e-5, "pair {k}: {}", f[k]);
            assert!(f[k] > f[k - 1]);
        }
        let t = cfg.arch_flags.attn_temp.unwrap();
        assert_eq!(t.floor, 8192);
        assert_eq!(t.q_scale(0), 1.0);
        assert_eq!(t.q_scale(8191), 1.0);
        assert!((t.q_scale(8192) - (1.0 + 0.1 * 2f32.ln())).abs() < 1e-7);
        assert!((t.q_scale(32767) - (1.0 + 0.1 * 4f32.ln())).abs() < 1e-7);
    }

    #[test]
    fn mistral3_without_scaling_keys_is_plain() {
        let cfg = LlamaConfig::from_gguf(&mistral3_gguf(
            "plain",
            &[
                "mistral3.rope.scaling.type",
                "mistral3.attention.temperature_scale",
            ],
        ))
        .unwrap();
        assert_eq!(cfg.rope_freq_factors(), None);
        assert_eq!(cfg.arch_flags.attn_temp, None);
        // A temperature without the band width it is measured in.
        let err = LlamaConfig::from_gguf(&mistral3_gguf(
            "nofloor",
            &["mistral3.rope.scaling.original_context_length"],
        ))
        .unwrap_err();
        assert!(matches!(err, EngineError::MissingMetadata(_)), "{err}");
    }

    #[test]
    fn rope_freq_factors_of_the_wrong_length_are_refused() {
        let err = LlamaConfig::from_gguf(&llama_gguf("short", Some(&[1.0, 2.0]))).unwrap_err();
        assert!(matches!(err, EngineError::MalformedConfig(_)), "{err}");
        let err =
            LlamaConfig::from_gguf(&llama_gguf("zero", Some(&[1.0, 0.0, 1.0, 1.0]))).unwrap_err();
        assert!(matches!(err, EngineError::MalformedConfig(_)), "{err}");
    }
}
