//! Llama-family transformer engine (Llama / Qwen 2 / Qwen 3 / Mistral and
//! the rest `config.rs` reads), from upstream's `aalpaca-engine/src/llama`.
//!
//! ```text
//!   tokens
//!     | token_embd
//!   for layer in 0..n_layers:
//!     x_norm = rmsnorm(x, attn_norm)
//!     q = W_q x_norm; k = W_k x_norm; v = W_v x_norm
//!     rope(q, position); rope(k, position)
//!     write k, v to KV cache at position
//!     scores = softmax(q K^T / sqrt(head_dim))
//!     attn   = scores V
//!     x += W_o attn
//!     x_norm = rmsnorm(x, ffn_norm)
//!     ffn = W_down (silu(W_gate x_norm) * W_up x_norm)
//!     x += ffn
//!   logits = W_lm_head rmsnorm(x, output_norm)
//! ```
//!
//! KLUDGE-CUT: `backend.rs` (the policy-bound `Backend` impl), `gpu_sched.rs`,
//! `spec.rs` and `vulkan.rs`; [`crate::model::Model`] drives these files.

pub mod config;
mod forward;
mod kv_cache;
#[cfg(all(feature = "metal", any(target_os = "macos", target_os = "ios")))]
pub mod metal;
#[cfg(test)]
mod test_support;
pub(crate) mod weights;

/// Default hard cap on a session's K/V window (upstream's
/// `backend::DEFAULT_SESSION_CONTEXT_CAP`). Llama 3.2 advertises
/// `context_length = 131072`, which would allocate gigabytes of K/V
/// before any weights load; [`crate::model::LoadOpts::ctx`] sets the real
/// window.
pub const DEFAULT_SESSION_CONTEXT_CAP: usize = 4096;

pub use config::{ArchFlags, AttnTemp, LlamaConfig, MlpActivation, MoeConfig};
pub use forward::{
    BatchScratch, LlamaState, SessionView, forward, forward_batch, forward_multi, forward_multi_ext,
};
pub use kv_cache::KvCache;
pub use weights::{LayerWeights, LlamaWeights, MoeWeights, Weight};
