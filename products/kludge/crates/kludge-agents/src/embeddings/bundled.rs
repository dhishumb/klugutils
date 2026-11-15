//! In-process ONNX embedder powered by fastembed. Loads `model.onnx` +
//! the tokenizer suite from `<model_dir>/<model>/` — lazily, on the
//! first embed, through [`super::lazy::LazyModel`]; construction only
//! checks the files are there. Every `embed()` runs on a blocking-pool
//! worker so the async runtime stays free for UI events. The model files
//! ship via `kludge fetch-models` or the kludge release tarball — see
//! `BundledEmbedConfig`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use fastembed::{TextEmbedding, TokenizerFiles, UserDefinedEmbeddingModel};
use sha2::{Digest, Sha256};

use kludge_config::BundledEmbedConfig;

use super::lazy::{Loader, LocalModel};

/// The cheap half of loading: the model dir resolves and `model.onnx`
/// exists. Run at construction so a missing bundle still reads as
/// "disabled" up front, without reading 127 MB.
pub fn validate(cfg: &BundledEmbedConfig, model: &str) -> Result<PathBuf, String> {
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
    Ok(dir)
}

/// The model's vector dimension from its `config.json` (`hidden_size`,
/// BERT-style; `dim` / `d_model` otherwise), without loading it. `None`
/// when the file is missing or says neither.
pub fn model_dim(dir: &Path) -> Option<usize> {
    let text = std::fs::read_to_string(dir.join("config.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    ["hidden_size", "dim", "d_model"]
        .iter()
        .find_map(|k| v.get(*k).and_then(|n| n.as_u64()))
        .map(|n| n as usize)
        .filter(|n| *n > 0)
}

/// The expensive half, deferred until an embed needs it.
pub fn loader(dir: PathBuf, sha256: String, threads: usize) -> Loader {
    Arc::new(move || {
        let model = load(&dir, &sha256, threads)?;
        Ok(Arc::new(model) as Arc<dyn LocalModel>)
    })
}

struct BundledModel {
    inner: TextEmbedding,
    /// fastembed batches with `par_chunks`, which would otherwise start
    /// rayon's global pool — one thread per core, alive for the rest of
    /// the process. A one-thread pool owned by the model goes away with
    /// it on unload. (Every call site embeds one text, so one batch.)
    pool: rayon::ThreadPool,
}

impl LocalModel for BundledModel {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let out = self
            .pool
            .install(|| self.inner.embed(vec![text], None))
            .map_err(|e| format!("fastembed embed: {e}"))?;
        out.into_iter()
            .next()
            .ok_or_else(|| "empty bundled embedding".to_string())
    }
}

fn load(dir: &Path, sha256: &str, threads: usize) -> Result<BundledModel, String> {
    let onnx_path = dir.join("model.onnx");
    if !sha256.is_empty() {
        verify_sha256(&onnx_path, sha256)?;
    }
    cap_ort_threads(threads)?;
    let onnx_file = read_file(&onnx_path)?;
    let tokenizer_files = TokenizerFiles {
        tokenizer_file: read_file(&dir.join("tokenizer.json"))?,
        config_file: read_file(&dir.join("config.json"))?,
        special_tokens_map_file: read_file(&dir.join("special_tokens_map.json"))?,
        tokenizer_config_file: read_file(&dir.join("tokenizer_config.json"))?,
    };
    let user_defined = UserDefinedEmbeddingModel::new(onnx_file, tokenizer_files);
    let inner = TextEmbedding::try_new_from_user_defined(user_defined, Default::default())
        .map_err(|e| format!("fastembed init: {e}"))?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .thread_name(|_| "kludge-embed".into())
        // Embedding a project is background work: never ahead of a frame.
        .start_handler(|_| kludge_tab_api::qos::background_work())
        .build()
        .map_err(|e| format!("embed pool: {e}"))?;
    Ok(BundledModel { inner, pool })
}

/// Cap ONNX Runtime's intra-op threads.
///
/// fastembed 4's `try_new_from_user_defined` hardcodes
/// `with_intra_threads(available_parallelism())` on the session and
/// exposes no knob. ort, though, disables per-session threads whenever
/// the global environment carries a thread pool — so committing one
/// sized `threads` before the first session is built is what actually
/// caps it. ONNX Runtime's environment is a process singleton, so this
/// happens once and the pool's (`threads - 1`) workers outlive an
/// unload; the model's memory does not. `0` leaves ORT's default.
fn cap_ort_threads(threads: usize) -> Result<(), String> {
    static ENV: OnceLock<Result<(), String>> = OnceLock::new();
    if threads == 0 {
        return Ok(());
    }
    ENV.get_or_init(|| {
        let opts = ort::environment::GlobalThreadPoolOptions::default()
            .with_intra_threads(threads)
            .and_then(|o| o.with_inter_threads(1))
            .and_then(|o| o.with_thread_manager(BackgroundThreads))
            .map_err(|e| format!("ort thread options: {e}"))?;
        ort::init()
            .with_name("kludge")
            .with_global_thread_pool(opts)
            .commit()
            .map(|_| ())
            .map_err(|e| format!("ort environment: {e}"))
    })
    .clone()
}

/// ONNX Runtime's pool threads, made here instead of by ORT so they are
/// named and run at the background-work class (a thread does not inherit
/// its creator's): embedding a project never takes a frame's core.
struct BackgroundThreads;

impl ort::environment::ThreadManager for BackgroundThreads {
    type Thread = std::thread::JoinHandle<()>;

    fn create(&mut self, worker: ort::environment::ThreadWorker) -> ort::Result<Self::Thread> {
        std::thread::Builder::new()
            .name("kludge-embed-ort".into())
            .spawn(move || {
                kludge_tab_api::qos::background_work();
                worker.work();
            })
            .map_err(|e| ort::Error::new(format!("ort pool thread: {e}")))
    }

    fn join(thread: Self::Thread) -> ort::Result<()> {
        thread
            .join()
            .map_err(|_| ort::Error::new("ort pool thread panicked"))
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))
}

fn verify_sha256(path: &Path, expected: &str) -> Result<(), String> {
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
