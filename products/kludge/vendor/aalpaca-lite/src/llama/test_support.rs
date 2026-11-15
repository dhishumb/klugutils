//! KLUDGE-MOVED: `tiny_cfg` / `tiny_weights`, verbatim from upstream's
//! `spec_scheduler.rs` test module (the scheduler itself is cut), so the
//! forward pass's own unit tests keep their two-layer, eight-token model.

use std::sync::Arc;

use super::config::LlamaConfig;
use super::{LayerWeights, LlamaWeights, Weight};

pub(crate) fn tiny_cfg(context_length: usize) -> LlamaConfig {
    LlamaConfig {
        architecture: "llama".to_string(),
        n_embd: 8,
        n_layers: 2,
        n_heads: 2,
        n_kv_heads: 1,
        head_dim: 4,
        ffn_size: 16,
        vocab_size: 8,
        context_length,
        rms_eps: 1e-5,
        rope_theta: 10_000.0,
        rope_dim: 4,
        rope_freq_factors: None,
        arch_flags: Default::default(),
        layer_geometry: Vec::new(),
    }
}

fn small_pattern(n: usize, seed: f32) -> Vec<f32> {
    (0..n).map(|i| (seed + i as f32) * 0.01).collect()
}

pub(crate) fn tiny_weights(cfg: &LlamaConfig) -> LlamaWeights {
    let layers: Vec<LayerWeights> = (0..cfg.n_layers)
        .map(|i| LayerWeights {
            attn_norm: vec![1.0; cfg.n_embd],
            attn_q: Weight::F32(small_pattern(
                cfg.n_embd * cfg.q_proj_size(),
                1.0 + i as f32,
            )),
            attn_k: Weight::F32(small_pattern(
                cfg.n_embd * cfg.kv_proj_size(),
                2.0 + i as f32,
            )),
            attn_v: Weight::F32(small_pattern(
                cfg.n_embd * cfg.kv_proj_size(),
                3.0 + i as f32,
            )),
            attn_output: Weight::F32(small_pattern(cfg.n_embd * cfg.n_embd, 4.0 + i as f32)),
            ffn_norm: vec![1.0; cfg.n_embd],
            ffn_gate: Weight::F32(small_pattern(cfg.n_embd * cfg.ffn_size, 5.0 + i as f32)),
            ffn_up: Weight::F32(small_pattern(cfg.n_embd * cfg.ffn_size, 6.0 + i as f32)),
            ffn_down: Weight::F32(small_pattern(cfg.ffn_size * cfg.n_embd, 7.0 + i as f32)),
            post_attn_norm: None,
            post_ffn_norm: None,
            attn_q_norm: None,
            attn_k_norm: None,
            moe: None,
            layer_output_scale: None,
        })
        .collect();
    LlamaWeights {
        token_embd: Arc::new(Weight::F32(small_pattern(cfg.vocab_size * cfg.n_embd, 0.5))),
        output_norm: vec![1.0; cfg.n_embd],
        output: Arc::new(Weight::F32(small_pattern(cfg.n_embd * cfg.vocab_size, 8.0))),
        layers,
        tied_lm_head: false,
    }
}
