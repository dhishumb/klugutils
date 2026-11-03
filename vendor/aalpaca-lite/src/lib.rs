//! aalpaca-lite: in-process inference for one small llama-family chat
//! model, from a stripped-down copy of aalpaca (commit 6252f9b).
//!
//! The engine files (`llama/`) and the leaf crates (`aalpaca-gguf`,
//! `-tensor`, `-quant`, `-tokenize`, `-sample`, `-kernels-portable`,
//! `-kernels-metal`) are upstream's; [`Model`] is the small sync front
//! that replaces upstream's policy-bound `backend.rs`:
//!
//! - [`Model::load`] maps the GGUF, reads its config and tokenizer, and
//!   starts the Metal path when it can (else the portable CPU path);
//! - [`Model::generate`] renders the chat template from the GGUF's own
//!   metadata, prefills (reusing the K/V of the longest prefix it shares
//!   with the previous prompt) and samples, streaming text to a callback;
//! - [`Model::generate_json`] does the same under a JSON / JSON-schema
//!   constraint.
//!
//! Everything is synchronous: the caller owns the thread. See
//! `VENDORED.md` for what was taken, what was cut and why.

pub mod llama;
pub mod memory;
pub mod model;
pub mod opts;
pub mod template;
pub mod vision;

#[doc(hidden)]
pub mod fixture;

pub use model::{ChatMessage, ComputePath, GenOpts, GenStats, LoadOpts, Model, Role};
pub use template::ChatTemplate;

/// Everything that can go wrong loading or running a model. KLUDGE-CUT:
/// upstream's policy / registry / not-loaded / vision variants are gone
/// with the crates they named.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    #[error("gguf: {0}")]
    Gguf(#[from] aalpaca_gguf::GgufError),

    #[error("quant: {0}")]
    Quant(#[from] aalpaca_quant::QuantError),

    #[error("tokenizer: {0}")]
    Tokenizer(#[from] aalpaca_tokenize::LoadError),

    #[error("missing required metadata: {0}")]
    MissingMetadata(&'static str),

    #[error("missing required metadata: {0}")]
    MissingMetadataOwned(String),

    #[error("missing required tensor: {0}")]
    MissingTensor(String),

    #[error("unsupported architecture: {0}")]
    UnsupportedArchitecture(String),

    #[error("malformed config: {0}")]
    MalformedConfig(String),

    #[error("malformed weights: {0}")]
    MalformedWeights(String),

    #[error("context overflow: the prompt needs {position} tokens but the window is {capacity}")]
    ContextOverflow { position: usize, capacity: usize },

    #[error("metal: {0}")]
    Metal(String),
}

#[cfg(feature = "metal")]
impl From<aalpaca_kernels_metal::MetalError> for EngineError {
    fn from(e: aalpaca_kernels_metal::MetalError) -> Self {
        EngineError::Metal(e.to_string())
    }
}
