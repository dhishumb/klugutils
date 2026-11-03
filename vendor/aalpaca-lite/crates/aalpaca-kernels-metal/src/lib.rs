//! Apple Metal compute kernels for aalpaca.
//!
//! This is the second of the two crates in the workspace where `unsafe`
//! is permitted (the other is `aalpaca-kernels-portable`). Every
//! `unsafe` block here is an FFI call into the Metal framework through
//! the `objc2-metal` bindings; the crate wraps them behind a safe API
//! that the engine's GPU forward pass builds on.
//!
//! Design, in one paragraph: a [`MetalContext`] owns the device, one
//! command queue, and one `MTLLibrary` compiled at first use from the
//! shader sources embedded with `include_str!` (no `xcrun metal` needed
//! at build time — the system framework compiles MSL at runtime).
//! Pipeline states are created lazily per kernel name and cached.
//! Weights are wrapped zero-copy from the GGUF mmap ([`buffer::MappedBuffer`]);
//! activations live in shared-storage buffers ([`buffer::SharedBuffer`])
//! that both CPU and GPU address. Kernels encode into a caller-supplied
//! compute encoder so a whole forward pass fits in one command buffer.
//!
//! On non-macOS targets the crate compiles to an empty shell so the
//! workspace builds everywhere; the engine only selects this backend
//! behind its `metal` feature on macOS.

#![cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]

pub mod account;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod buffer;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod context;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod gemv;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod ops;

pub use account::{MemoryAccount, allocated_bytes};
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use buffer::{MappedBuffer, SharedBuffer};
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use context::{CommandBatch, MetalContext, Profiler};
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use gemv::QuantKind;

/// Everything that can go wrong talking to Metal. Stringly-typed on
/// purpose: the underlying `NSError` descriptions are the only useful
/// payload and the engine just needs to log and fall back to the CPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetalError {
    /// No Metal device on this machine (or a non-macOS build).
    NoDevice,
    /// Shader source failed to compile; carries the compiler diagnostics.
    Compile(String),
    /// A kernel named in the source could not be turned into a pipeline.
    Pipeline(String),
    /// Buffer allocation or wrapping failed.
    Buffer(String),
    /// The command buffer finished with an error status.
    Execution(String),
    /// A kernel was asked for shapes it can't run.
    Shape(String),
    /// The device lacks a feature the kernels need (Apple GPU family 7,
    /// A14 / M1 and later, for `simdgroup_matrix`); the CPU path applies.
    Unsupported(String),
}

impl std::fmt::Display for MetalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MetalError::NoDevice => write!(f, "no Metal device available"),
            MetalError::Compile(s) => write!(f, "Metal shader compile failed: {s}"),
            MetalError::Pipeline(s) => write!(f, "Metal pipeline creation failed: {s}"),
            MetalError::Buffer(s) => write!(f, "Metal buffer error: {s}"),
            MetalError::Execution(s) => write!(f, "Metal command buffer failed: {s}"),
            MetalError::Shape(s) => write!(f, "Metal kernel shape error: {s}"),
            MetalError::Unsupported(s) => write!(f, "Metal device not supported: {s}"),
        }
    }
}

impl std::error::Error for MetalError {}

/// The complete shader library source: shared declarations first, then
/// one section per kernel. Order matters only for `common.metal`.
pub const SHADER_SOURCE: &str = concat!(
    include_str!("shaders/common.metal"),
    "\n",
    include_str!("shaders/gemv_q8_0.metal"),
    "\n",
    include_str!("shaders/gemv_q4_k.metal"),
    "\n",
    include_str!("shaders/gemv_q5_k.metal"),
    "\n",
    include_str!("shaders/gemv_q6_k.metal"),
    "\n",
    include_str!("shaders/gemv_q3_k.metal"),
    "\n",
    include_str!("shaders/elementwise.metal"),
    "\n",
    include_str!("shaders/attention.metal"),
    "\n",
    include_str!("shaders/gemm.metal"),
    "\n",
    include_str!("shaders/gemm_frag.metal"),
    "\n",
    include_str!("shaders/gemm_frag8.metal"),
    "\n",
    include_str!("shaders/gemm_reg.metal"),
    "\n",
    include_str!("shaders/gemv_float.metal"),
    "\n",
    include_str!("shaders/gemv_rows.metal"),
    "\n",
    include_str!("shaders/gemv_multi.metal"),
    "\n",
    include_str!("shaders/gemv_rm.metal"),
    "\n",
    include_str!("shaders/moe.metal"),
    "\n",
    include_str!("shaders/vision.metal"),
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_source_has_every_kernel() {
        // The matvec kernels are macro-generated per kind and rows-per-
        // simdgroup; the runtime compile resolves them, so check the
        // generator lines and one hand-written kernel.
        for k in [
            "GEMV_KERNELS_FOR(1)",
            "GEMV_KERNELS_FOR(8)",
            "GEMV_MULTI_KERNELS_FOR(4)",
            "kernel void moe_topk(",
            "kernel void attn_merge_splits(",
        ] {
            assert!(SHADER_SOURCE.contains(k), "{k} missing");
        }
        assert!(SHADER_SOURCE.contains("struct GemvParams"));
    }

    #[test]
    fn errors_display_their_payload() {
        let e = MetalError::Compile("line 3: boom".into());
        assert_eq!(e.to_string(), "Metal shader compile failed: line 3: boom");
        assert_eq!(
            MetalError::NoDevice.to_string(),
            "no Metal device available"
        );
    }
}
