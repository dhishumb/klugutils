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
    let mut llm = false;
    let mut model_override: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--force" => {
                force = true;
                i += 1;
            }
            "--llm" => {
                llm = true;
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

    let (cfg, warn) = crate::config_cmd::cli_config()?;
    if let Some(w) = warn {
        eprintln!("fetch-models: config warning - {w}");
    }
    if llm {
        return fetch_llm(&rt, &cfg, force, model_override);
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
    if already_present(&dest_dir, "model.onnx", force) {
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
             kludge fetch-models [--force] [--model NAME]\n  \
             kludge fetch-models --llm [--force] [--model NAME]\n\
         \n\
         Reads `[router.embeddings.bundled]` from the `config` document for\n\
         release_repo / release_tag / release_asset and the destination dir,\n\
         and `[network]` for proxy / ca_bundle / extra_headers. With --llm,\n\
         `[router.local]`: the in-process LLM's release asset (one file, or\n\
         parts joined in order; one sha256 for the whole), into\n\
         <models>/llm/<model>/model.gguf.\n\
         \n\
         options:\n  \
             --force          Re-download even if the model is already there.\n  \
             --llm            The local LLM ([router.local]) instead of the embedder.\n  \
             --model NAME     Override the model directory name (default: [router.embeddings] model,\n                   \
                              or [router.local] model with --llm).\n"
    );
}

/// Whether `<dest_dir>/<marker>` is there already (and `force` is off),
/// saying so.
fn already_present(dest_dir: &Path, marker: &str, force: bool) -> bool {
    let p = dest_dir.join(marker);
    let there = p.exists() && !force;
    if there {
        eprintln!(
            "fetch-models: {} already present (pass --force to re-download)",
            p.display()
        );
    }
    there
}

/// `kludge fetch-models --llm`: `[router.local]`'s release asset(s) into
/// `<models>/llm/<model>/model.gguf`.
fn fetch_llm(
    rt: &tokio::runtime::Handle,
    cfg: &kludge_config::Config,
    force: bool,
    model_override: Option<String>,
) -> color_eyre::Result<()> {
    let local = &cfg.router.local;
    let model = model_override
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| local.model.clone());
    if model.trim().is_empty() {
        return Err(eyre!(
            "fetch-models --llm: no model selected - set `[router.local] model = \"...\"` or pass --model NAME"
        ));
    }
    if local.release_asset.is_empty() || local.release_tag.is_empty() {
        return Err(eyre!(
            "fetch-models --llm: `[router.local]` needs release_tag and release_asset (the release's file names)"
        ));
    }
    let dest_dir = cfg
        .router
        .embeddings
        .bundled
        .resolved_model_dir()
        .join("llm")
        .join(&model);
    if already_present(&dest_dir, "model.gguf", force) {
        return Ok(());
    }
    fs::create_dir_all(&dest_dir)?;
    let net = cfg.network.overlay(&cfg.router.embeddings.network);
    let mut parts = Vec::new();
    for (i, asset) in local.release_asset.iter().enumerate() {
        let url = format!(
            "https://github.com/{}/releases/download/{}/{}",
            local.release_repo, local.release_tag, asset
        );
        let part = dest_dir.join(format!(".part{i}"));
        eprintln!(
            "fetch-models: downloading {url} ({} of {})",
            i + 1,
            local.release_asset.len()
        );
        if let Err(e) = rt.block_on(download_to(&url, &part, &net)) {
            remove_all(&parts);
            let _ = fs::remove_file(&part);
            return Err(eyre!(
                "fetch-models --llm: {e}\n\
                 If your network blocks GitHub Releases, fetch the asset(s) manually \
                 and place the GGUF at {}.",
                dest_dir.join("model.gguf").display()
            ));
        }
        parts.push(part);
    }
    let tarball = local
        .release_asset
        .first()
        .is_some_and(|a| a.contains(".tar.gz") || a.contains(".tgz"));
    match join_check_place(&parts, &local.sha256, &dest_dir, tarball) {
        Ok(()) => {
            eprintln!(
                "fetch-models: {} ready",
                dest_dir.join("model.gguf").display()
            );
            Ok(())
        }
        Err(e) => Err(eyre!("fetch-models --llm: {e}")),
    }
}

fn remove_all(paths: &[std::path::PathBuf]) {
    for p in paths {
        let _ = fs::remove_file(p);
    }
}

/// The parts, read in order as one stream.
fn chained(parts: &[std::path::PathBuf]) -> io::Result<Box<dyn io::Read>> {
    let mut r: Box<dyn io::Read> = Box::new(io::empty());
    for p in parts {
        r = Box::new(io::Read::chain(r, fs::File::open(p)?));
    }
    Ok(r)
}

/// Join `parts` (in order), check the whole's sha256 (`expected`, empty
/// = no check), then put it in place: extracted into `dest_dir` when it
/// is a tarball (it holds `model.gguf`, its LICENSE and SOURCE), else
/// written as `dest_dir/model.gguf`. The parts are removed either way; a
/// mismatch places nothing.
pub(crate) fn join_check_place(
    parts: &[std::path::PathBuf],
    expected: &str,
    dest_dir: &Path,
    tarball: bool,
) -> Result<(), String> {
    use io::Read;
    use sha2::{Digest, Sha256};
    let result = (|| -> Result<(), String> {
        if !expected.trim().is_empty() {
            let mut h = Sha256::new();
            let mut r = chained(parts).map_err(|e| format!("read parts: {e}"))?;
            let mut buf = vec![0u8; 1 << 20];
            loop {
                let n = r.read(&mut buf).map_err(|e| format!("read parts: {e}"))?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            let got = format!("{:x}", h.finalize());
            if !got.eq_ignore_ascii_case(expected.trim()) {
                return Err(format!(
                    "sha256 mismatch - expected {}, got {got}; nothing was installed",
                    expected.trim()
                ));
            }
        }
        let r = chained(parts).map_err(|e| format!("read parts: {e}"))?;
        if tarball {
            let gz = flate2::read::GzDecoder::new(r);
            tar::Archive::new(gz)
                .unpack(dest_dir)
                .map_err(|e| format!("extract: {e}"))?;
            if !dest_dir.join("model.gguf").exists() {
                return Err("the tarball holds no model.gguf".into());
            }
        } else {
            let tmp = dest_dir.join(".model.gguf.tmp");
            let mut out = fs::File::create(&tmp).map_err(|e| format!("write: {e}"))?;
            let mut r = r;
            io::copy(&mut r, &mut out).map_err(|e| format!("write: {e}"))?;
            fs::rename(&tmp, dest_dir.join("model.gguf")).map_err(|e| format!("rename: {e}"))?;
        }
        Ok(())
    })();
    remove_all(parts);
    result
}

/// A client honouring `[network]` (proxy, CA bundle, timeout).
fn client_for(net: &NetworkConfig, default_timeout_ms: u64) -> color_eyre::Result<reqwest::Client> {
    let mut b = reqwest::Client::builder();
    let timeout_ms = if net.timeout_ms != 0 {
        net.timeout_ms
    } else {
        default_timeout_ms
    };
    b = b.timeout(Duration::from_millis(timeout_ms));
    if !net.proxy.is_empty() {
        b = b.proxy(reqwest::Proxy::all(&net.proxy)?);
    }
    if !net.ca_bundle.is_empty() {
        let pem = fs::read(&net.ca_bundle)?;
        b = b.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
    }
    Ok(b.build()?)
}

/// Stream `url` into `dest` (a part file: a model is gigabytes, so never
/// held in memory).
async fn download_to(url: &str, dest: &Path, net: &NetworkConfig) -> color_eyre::Result<()> {
    use std::io::Write;
    // Gigabytes: an hour before the transfer counts as stuck.
    let client = client_for(net, 3_600_000)?;
    let mut req = client.get(url);
    for (k, v) in net.resolved_headers() {
        req = req.header(k, v);
    }
    let mut resp = req.send().await?;
    if !resp.status().is_success() {
        return Err(eyre!("download status {}", resp.status()));
    }
    let mut f = io::BufWriter::new(fs::File::create(dest)?);
    while let Some(chunk) = resp.chunk().await? {
        f.write_all(&chunk)?;
    }
    f.flush()?;
    Ok(())
}

async fn download_and_extract(
    url: &str,
    dest_dir: &Path,
    net: &NetworkConfig,
    expected_sha: &str,
) -> color_eyre::Result<()> {
    let client = client_for(net, 60_000)?;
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

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::join_check_place;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kludge-fetch-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sha(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(bytes))
    }

    /// A tarball holding `model.gguf` and a LICENSE, as `models-v2` ships.
    fn tarball(model: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let gz = flate2::write::GzEncoder::new(&mut out, flate2::Compression::fast());
            let mut t = tar::Builder::new(gz);
            for (name, data) in [("model.gguf", model), ("LICENSE", b"MIT".as_slice())] {
                let mut h = tar::Header::new_gnu();
                h.set_size(data.len() as u64);
                h.set_mode(0o644);
                h.set_cksum();
                t.append_data(&mut h, name, data).unwrap();
            }
            t.into_inner().unwrap().finish().unwrap();
        }
        out
    }

    /// `bytes` split into `n` part files under `dir`.
    fn split(dir: &Path, bytes: &[u8], n: usize) -> Vec<PathBuf> {
        let size = bytes.len().div_ceil(n);
        bytes
            .chunks(size)
            .enumerate()
            .map(|(i, c)| {
                let p = dir.join(format!(".part{i}"));
                std::fs::write(&p, c).unwrap();
                p
            })
            .collect()
    }

    #[test]
    fn fetch_llm_joins_parts_and_checks_the_sha() {
        let model: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        // A split tarball: extracted, LICENSE kept, parts removed.
        let d = temp("tar");
        let tgz = tarball(&model);
        let parts = split(&d, &tgz, 3);
        join_check_place(&parts, &sha(&tgz), &d, true).unwrap();
        assert_eq!(std::fs::read(d.join("model.gguf")).unwrap(), model);
        assert!(d.join("LICENSE").exists());
        assert!(parts.iter().all(|p| !p.exists()), "the parts are removed");
        // A bare GGUF in two parts: joined into model.gguf.
        let d = temp("raw");
        let parts = split(&d, &model, 2);
        join_check_place(&parts, &sha(&model).to_uppercase(), &d, false).unwrap();
        assert_eq!(std::fs::read(d.join("model.gguf")).unwrap(), model);
        // No sha pinned: no check, still joined.
        let d = temp("nosha");
        let parts = split(&d, &model, 1);
        join_check_place(&parts, "", &d, false).unwrap();
        assert!(d.join("model.gguf").exists());
    }

    #[test]
    fn a_part_sha_mismatch_is_refused() {
        // Not periodic: two halves of it differ, so their order matters.
        let model: Vec<u8> = (0..18_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let d = temp("bad");
        let parts = split(&d, &model, 2);
        let e = join_check_place(&parts, &sha(b"something else"), &d, false).unwrap_err();
        assert!(e.contains("sha256 mismatch"), "{e}");
        assert!(!d.join("model.gguf").exists(), "nothing installed");
        assert!(parts.iter().all(|p| !p.exists()));
        // A wrong part order is a mismatch too.
        let d = temp("order");
        let mut parts = split(&d, &model, 2);
        parts.reverse();
        assert!(join_check_place(&parts, &sha(&model), &d, false).is_err());
    }
}
