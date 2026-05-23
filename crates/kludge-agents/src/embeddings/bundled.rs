//! In-process ONNX embedder powered by fastembed. Loads
//! `model.onnx` + the tokenizer suite from `<model_dir>/<model>/`
//! at construction time, then runs every `embed()` call on a
//! blocking thread pool worker so the async runtime stays free for
//! UI events. The model files ship via `kludge fetch-models` or the
//! kludge release tarball — see `BundledEmbedConfig`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fastembed::{TextEmbedding, TokenizerFiles, UserDefinedEmbeddingModel};
use sha2::{Digest, Sha256};

use kludge_config::BundledEmbedConfig;

#[derive(Clone)]
pub struct BundledBackend {
    inner: Arc<TextEmbedding>,
}

impl BundledBackend {
    pub fn build(cfg: &BundledEmbedConfig, model: &str) -> Result<Self, String> {
        if model.is_empty() {
            return Err(
                "embeddings.model is empty (bundled backend expects a model dir name, e.g. \"bge-small-en-v1.5\")"
                    .into(),
            );
        }
        let dir = cfg.resolved_model_dir().join(model);
        let onnx_path = dir.join("model.onnx");
        if !onnx_path.exists() {
            return Err(format!(
                "missing {}; run `kludge fetch-models` or drop the bundle into {}",
                onnx_path.display(),
                dir.display()
            ));
        }
        if !cfg.sha256.is_empty() {
            verify_sha256(&onnx_path, &cfg.sha256)?;
        }
        let onnx_file = read_file(&onnx_path)?;
        let tokenizer_files = TokenizerFiles {
            tokenizer_file: read_file(&dir.join("tokenizer.json"))?,
            config_file: read_file(&dir.join("config.json"))?,
            special_tokens_map_file: read_file(&dir.join("special_tokens_map.json"))?,
            tokenizer_config_file: read_file(&dir.join("tokenizer_config.json"))?,
        };
        let user_defined = UserDefinedEmbeddingModel::new(onnx_file, tokenizer_files);
        let te = TextEmbedding::try_new_from_user_defined(user_defined, Default::default())
            .map_err(|e| format!("fastembed init: {e}"))?;
        Ok(Self {
            inner: Arc::new(te),
        })
    }

    pub async fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let model = self.inner.clone();
        let owned = text.to_string();
        tokio::task::spawn_blocking(move || {
            let out = model
                .embed(vec![owned], None)
                .map_err(|e| format!("fastembed embed: {e}"))?;
            out.into_iter()
                .next()
                .ok_or_else(|| "empty bundled embedding".to_string())
        })
        .await
        .map_err(|e| format!("bundled embed task: {e}"))?
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))
}

fn verify_sha256(path: &PathBuf, expected: &str) -> Result<(), String> {
    let bytes = read_file(path)?;
    let mut h = Sha256::new();
    h.update(&bytes);
    let got = format!("{:x}", h.finalize());
    if got.eq_ignore_ascii_case(expected.trim()) {
        Ok(())
    } else {
        Err(format!(
            "sha256 mismatch on {}: expected {}, got {}",
            path.display(),
            expected,
            got
        ))
    }
}
