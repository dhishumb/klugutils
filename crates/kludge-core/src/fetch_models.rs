//! `kludge fetch-models` — download the bundled-embedder model files
//! from a tagged GitHub release asset and extract them into the
//! configured model directory. Designed for the air-gap-friendly path:
//! one explicit subcommand, no implicit network calls from the TUI.
//!
//! Layout contract: the tarball is expected to contain the model files
//! (`model.onnx`, `tokenizer.json`, `config.json`,
//! `special_tokens_map.json`, `tokenizer_config.json`) directly at its
//! root — they get extracted into `<model_dir>/<model>/`.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use color_eyre::eyre::eyre;
use kludge_config::NetworkConfig;

pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    let mut force = false;
    let mut model_override: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--force" => {
                force = true;
                i += 1;
            }
            "--model" if i + 1 < args.len() => {
                model_override = Some(args[i + 1].clone());
                i += 2;
            }
            "--help" | "-h" => {
                print_help();
                return Ok(());
            }
            other => return Err(eyre!("fetch-models: unknown arg {other:?}")),
        }
    }

    let (cfg, warn) = crate::config_cmd::cli_config(rt.clone())?;
    if let Some(w) = warn {
        eprintln!("fetch-models: config warning - {w}");
    }
    let bundled = &cfg.router.embeddings.bundled;
    let effective_net = cfg.network.overlay(&cfg.router.embeddings.network);
    let model = model_override
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| cfg.router.embeddings.model.clone());

    if model.is_empty() {
        return Err(eyre!(
            "fetch-models: no model selected - set `[router.embeddings] model = \"...\"` or pass --model NAME"
        ));
    }
    if bundled.release_asset.is_empty() || bundled.release_tag.is_empty() {
        return Err(eyre!(
            "fetch-models: `[router.embeddings.bundled]` needs both release_tag and release_asset"
        ));
    }

    let dest_dir = bundled.resolved_model_dir().join(&model);
    let onnx = dest_dir.join("model.onnx");
    if onnx.exists() && !force {
        eprintln!(
            "fetch-models: {} already present (pass --force to re-download)",
            onnx.display()
        );
        return Ok(());
    }
    fs::create_dir_all(&dest_dir)?;

    let url = format!(
        "https://github.com/{}/releases/download/{}/{}",
        bundled.release_repo, bundled.release_tag, bundled.release_asset
    );
    eprintln!("fetch-models: downloading {url}");

    match rt.block_on(download_and_extract(
        &url,
        &dest_dir,
        &effective_net,
        &bundled.sha256,
    )) {
        Ok(()) => {
            eprintln!("fetch-models: extracted into {}", dest_dir.display());
            Ok(())
        }
        Err(e) => Err(eyre!(
            "fetch-models: {e}\n\
             If your network blocks GitHub Releases, fetch {} manually \
             and extract its contents into {}.",
            url,
            dest_dir.display()
        )),
    }
}

fn print_help() {
    eprintln!(
        "kludge fetch-models - download the bundled-embedder model files\n\
         \n\
         USAGE:\n  \
             kludge fetch-models [--force] [--model NAME]\n\
         \n\
         Reads `[router.embeddings.bundled]` from the `config` document for\n\
         release_repo / release_tag / release_asset and the destination dir,\n\
         and `[network]` for proxy / ca_bundle / extra_headers.\n\
         \n\
         options:\n  \
             --force          Re-download even if model.onnx already exists.\n  \
             --model NAME     Override the model directory name (default: [router.embeddings] model).\n"
    );
}

async fn download_and_extract(
    url: &str,
    dest_dir: &Path,
    net: &NetworkConfig,
    expected_sha: &str,
) -> color_eyre::Result<()> {
    let mut b = reqwest::Client::builder();
    let timeout_ms = if net.timeout_ms != 0 {
        net.timeout_ms
    } else {
        60_000
    };
    b = b.timeout(Duration::from_millis(timeout_ms));
    if !net.proxy.is_empty() {
        b = b.proxy(reqwest::Proxy::all(&net.proxy)?);
    }
    if !net.ca_bundle.is_empty() {
        let pem = fs::read(&net.ca_bundle)?;
        b = b.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
    }
    let client = b.build()?;

    let mut req = client.get(url);
    for (k, v) in net.resolved_headers() {
        req = req.header(k, v);
    }
    let resp = req.send().await?;
    if !resp.status().is_success() {
        return Err(eyre!("download status {}", resp.status()));
    }
    let bytes = resp.bytes().await?;

    if !expected_sha.is_empty() {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(&bytes);
        let got = format!("{:x}", h.finalize());
        if !got.eq_ignore_ascii_case(expected_sha.trim()) {
            return Err(eyre!(
                "sha256 mismatch - expected {}, got {}",
                expected_sha,
                got
            ));
        }
    }

    let cursor = io::Cursor::new(bytes.as_ref());
    let gz = flate2::read::GzDecoder::new(cursor);
    let mut archive = tar::Archive::new(gz);
    archive.unpack(dest_dir)?;
    Ok(())
}
