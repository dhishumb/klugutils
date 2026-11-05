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
use std::path::{Path, PathBuf};
use std::time::Duration;

use color_eyre::eyre::eyre;
use kludge_config::NetworkConfig;

/// The flags `kludge fetch-models` takes (`completions.rs` offers them).
pub(crate) const FLAGS: &[&str] = &["--llm", "--from", "--force", "--model", "--help"];

/// `kludge fetch-models`'s arguments.
#[derive(Debug, Default, PartialEq)]
struct FetchArgs {
    force: bool,
    llm: bool,
    model: Option<String>,
    /// `--from`: files on disk in place of a download (with `--llm`).
    from: Vec<PathBuf>,
    help: bool,
}

/// Parse the arguments after `fetch-models` (pure).
fn parse_args(args: &[String]) -> Result<FetchArgs, String> {
    let mut a = FetchArgs::default();
    let mut from_given = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--force" => a.force = true,
            "--llm" => a.llm = true,
            "--model" if i + 1 < args.len() => {
                a.model = Some(args[i + 1].clone());
                i += 1;
            }
            "--from" => {
                // Every word up to the next flag: the asset, or its parts
                // in order.
                from_given = true;
                while i + 1 < args.len() && !args[i + 1].starts_with("--") {
                    a.from.push(PathBuf::from(&args[i + 1]));
                    i += 1;
                }
            }
            "--help" | "-h" => a.help = true,
            other => return Err(format!("fetch-models: unknown arg {other:?}")),
        }
        i += 1;
    }
    if from_given && a.from.is_empty() {
        return Err("fetch-models: --from needs a file (the asset, or its parts in order)".into());
    }
    if from_given && !a.llm {
        return Err("fetch-models: --from installs the local LLM: pass --llm too".into());
    }
    Ok(a)
}

pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    let FetchArgs {
        force,
        llm,
        model: model_override,
        from,
        help,
    } = parse_args(args).map_err(|e| eyre!("{e}"))?;
    if help {
        print_help();
        return Ok(());
    }

    let (cfg, warn) = crate::config_cmd::cli_config()?;
    if let Some(w) = warn {
        eprintln!("fetch-models: config warning - {w}");
    }
    if llm {
        return fetch_llm(&rt, &cfg, force, model_override, &from);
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
    // Nothing is unpacked unchecked: an empty pin refuses before the
    // download.
    if bundled.release_sha256.trim().is_empty() {
        return Err(eyre!(UNPINNED_ASSET));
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
        &bundled.release_sha256,
    )) {
        Ok(()) => {
            eprintln!("fetch-models: extracted into {}", dest_dir.display());
            eprintln!(
                "fetch-models: {}",
                after_fetch_line(
                    crate::server::server_running(),
                    &cfg.router.embeddings,
                    &model
                )
            );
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

/// The refusal for a bundled-embedder fetch with no pin.
const UNPINNED_ASSET: &str = "fetch-models: `[router.embeddings.bundled] release_sha256` is empty - set it to the release asset's sha256 (shasum -a 256 <asset>); nothing is unpacked unchecked";

fn print_help() {
    eprintln!(
        "kludge fetch-models - download the bundled-embedder model files\n\
         \n\
         USAGE:\n  \
             kludge fetch-models [--force] [--model NAME]\n  \
             kludge fetch-models --llm [--force] [--model NAME]\n  \
             kludge fetch-models --llm --from <file>... [--force] [--model NAME]\n\
         \n\
         Reads `[router.embeddings.bundled]` from the `config` document for\n\
         release_repo / release_tag / release_asset and the destination dir,\n\
         and `[network]` for proxy / ca_bundle (its extra_headers are for\n\
         the gateway, never sent to GitHub). With --llm,\n\
         `[router.local]`: the in-process LLM's release asset (one file, or\n\
         parts joined in order; one sha256 for the whole), into\n\
         <models>/llm/<model>/model.gguf.\n\
         \n\
         The models-v3 release is in a private repo: where the download gets\n\
         a 404, fetch the asset yourself and install it from the file:\n  \
             gh release download models-v3 -R dhishumb/kludge -p 'llama3.2-3b-v3.tar.gz'\n  \
             kludge fetch-models --llm --from llama3.2-3b-v3.tar.gz\n\
         \n\
         options:\n  \
             --force          Re-download (or re-install) even if the model is already there.\n  \
             --llm            The local LLM ([router.local]) instead of the embedder.\n  \
             --from FILE...   With --llm: install from files on disk (the asset, or its parts in\n                   \
                              order) instead of downloading; checked against [router.local] sha256\n                   \
                              (a mismatch installs nothing). The files are left where they are.\n  \
             --model NAME     Override the model directory name (default: [router.embeddings] model,\n                   \
                              or [router.local] model with --llm).\n"
    );
}

/// Whether `<dest_dir>/<marker>` is there already (and `force` is off),
/// saying so.
/// What happens next with the model just fetched: a running server whose
/// `[router.embeddings]` is bundled with this model finds the files on
/// its next search (a disabled bundled embedder looks again every 30 s,
/// on use); one configured otherwise follows a config change (a reload
/// rebuilds its embedder); with no server, the next start uses them.
pub(crate) fn after_fetch_line(
    server_running: bool,
    cfg: &kludge_config::EmbeddingsConfig,
    fetched: &str,
) -> String {
    if !server_running {
        return "the server uses it when it starts".into();
    }
    if !matches!(cfg.backend, kludge_config::EmbeddingBackend::Bundled) {
        return "set [router.embeddings] backend = \"bundled\" to use it (kludge config edit; \
                the running server follows the change)"
            .into();
    }
    if cfg.model != fetched {
        return format!(
            "set [router.embeddings] model = \"{fetched}\" to use it (kludge config edit; \
             the running server follows the change)"
        );
    }
    "the running server picks it up on its next search".into()
}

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
/// `<models>/llm/<model>/model.gguf`; with `--from`, the files on disk
/// instead of a download.
fn fetch_llm(
    rt: &tokio::runtime::Handle,
    cfg: &kludge_config::Config,
    force: bool,
    model_override: Option<String>,
    from: &[PathBuf],
) -> color_eyre::Result<()> {
    let local = &cfg.router.local;
    let dest_dir = llm_dest(cfg, model_override)?;
    if !from.is_empty() {
        return install_from(from, &local.sha256, &dest_dir, force)
            .map_err(|e| eyre!("fetch-models --llm: {e}"));
    }
    if local.release_asset.is_empty() || local.release_tag.is_empty() {
        return Err(eyre!(
            "fetch-models --llm: `[router.local]` needs release_tag and release_asset (the release's file names)"
        ));
    }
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
            let mut msg = format!("fetch-models --llm: {}", e.why);
            if let Some(hint) = e.status.and_then(|s| {
                private_release_hint(
                    s,
                    &local.release_repo,
                    &local.release_tag,
                    &local.release_asset,
                )
            }) {
                msg.push('\n');
                msg.push_str(&hint);
            }
            msg.push_str(
                "\nIf your network blocks GitHub Releases, fetch the asset(s) another way \
                 and run kludge fetch-models --llm --from <file>... (the parts in order).",
            );
            return Err(eyre!("{msg}"));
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

/// Where `--llm` installs: `<models>/llm/<model>/` (`--model` over
/// `[router.local] model`).
fn llm_dest(
    cfg: &kludge_config::Config,
    model_override: Option<String>,
) -> color_eyre::Result<PathBuf> {
    let model = model_override
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| cfg.router.local.model.clone());
    if model.trim().is_empty() {
        return Err(eyre!(
            "fetch-models --llm: no model selected - set `[router.local] model = \"...\"` or pass --model NAME"
        ));
    }
    Ok(cfg
        .router
        .embeddings
        .bundled
        .resolved_model_dir()
        .join("llm")
        .join(model.trim()))
}

/// `--from`: the asset (or its parts, in order) already on disk, checked
/// against `expected` and placed into `dest_dir` as a download would be.
/// The files themselves are never removed.
fn install_from(
    from: &[PathBuf],
    expected: &str,
    dest_dir: &Path,
    force: bool,
) -> Result<(), String> {
    if let Some(missing) = from.iter().find(|f| !f.is_file()) {
        return Err(format!("--from {}: no such file", missing.display()));
    }
    if already_present(dest_dir, "model.gguf", force) {
        return Ok(());
    }
    fs::create_dir_all(dest_dir).map_err(|e| format!("{}: {e}", dest_dir.display()))?;
    eprintln!(
        "fetch-models: installing from {}",
        from.iter()
            .map(|f| f.display().to_string())
            .collect::<Vec<_>>()
            .join(" + ")
    );
    check_place(from, expected, dest_dir, is_tarball(&from[0]))?;
    eprintln!(
        "fetch-models: {} ready",
        dest_dir.join("model.gguf").display()
    );
    Ok(())
}

/// Whether the file (the first part) is a gzip stream: by its name, else
/// by the gzip magic, so parts named `xaa` / `xab` work too.
fn is_tarball(first: &Path) -> bool {
    use io::Read;
    let name = first
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name.contains(".tar.gz") || name.contains(".tgz") {
        return true;
    }
    let mut magic = [0u8; 2];
    fs::File::open(first)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok_and(|()| magic == [0x1f, 0x8b])
}

/// The line a failed `--llm` download adds when GitHub answered 404, 401
/// or 403: the release may be private, so name the way round it.
pub(crate) fn private_release_hint(
    status: u16,
    repo: &str,
    tag: &str,
    assets: &[String],
) -> Option<String> {
    if !matches!(status, 401 | 403 | 404) {
        return None;
    }
    let names = assets.join(" ");
    let patterns: String = assets.iter().map(|a| format!(" -p '{a}'")).collect();
    Some(format!(
        "the release may be private: download {names} yourself \
         (gh release download {tag} -R {repo}{patterns}, or the release page) \
         and run kludge fetch-models --llm --from {names}"
    ))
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

/// [`check_place`], then the parts (the downloader's temporary files) are
/// removed either way.
pub(crate) fn join_check_place(
    parts: &[std::path::PathBuf],
    expected: &str,
    dest_dir: &Path,
    tarball: bool,
) -> Result<(), String> {
    let result = check_place(parts, expected, dest_dir, tarball);
    remove_all(parts);
    result
}

/// Join `parts` (in order), check the whole's sha256 (`expected`, empty
/// = no check), then put it in place: extracted into `dest_dir` when it
/// is a tarball (it holds `model.gguf`, its LICENSE and SOURCE), else
/// written as `dest_dir/model.gguf`. A mismatch places nothing; the parts
/// are left alone.
fn check_place(
    parts: &[std::path::PathBuf],
    expected: &str,
    dest_dir: &Path,
    tarball: bool,
) -> Result<(), String> {
    use io::Read;
    use sha2::{Digest, Sha256};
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

/// Why a download failed, with the HTTP status when the server answered.
struct DownloadFailed {
    status: Option<u16>,
    why: String,
}

impl<E: std::fmt::Display> From<E> for DownloadFailed {
    fn from(e: E) -> Self {
        Self {
            status: None,
            why: e.to_string(),
        }
    }
}

/// Stream `url` into `dest` (a part file: a model is gigabytes, so never
/// held in memory).
async fn download_to(url: &str, dest: &Path, net: &NetworkConfig) -> Result<(), DownloadFailed> {
    use std::io::Write;
    // Gigabytes: an hour before the transfer counts as stuck.
    let client = client_for(net, 3_600_000)?;
    // No `[network] extra_headers`: they are for the configured gateway,
    // and this is GitHub (and its CDN, after the redirect).
    let mut resp = client.get(url).send().await?;
    if !resp.status().is_success() {
        return Err(DownloadFailed {
            status: Some(resp.status().as_u16()),
            why: format!("download status {}", resp.status()),
        });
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
    if expected_sha.trim().is_empty() {
        return Err(eyre!(UNPINNED_ASSET));
    }
    let client = client_for(net, 60_000)?;
    // No `[network] extra_headers` (see `download_to`).
    let resp = client.get(url).send().await?;
    if !resp.status().is_success() {
        return Err(eyre!("download status {}", resp.status()));
    }
    let bytes = resp.bytes().await?;
    check_and_unpack(&bytes, dest_dir, expected_sha)
}

/// The bundled-embedder tarball `bytes` unpacked into `dest_dir` - only
/// when its sha256 is `expected_sha` (an empty pin refuses: nothing is
/// unpacked unchecked).
fn check_and_unpack(bytes: &[u8], dest_dir: &Path, expected_sha: &str) -> color_eyre::Result<()> {
    if expected_sha.trim().is_empty() {
        return Err(eyre!(UNPINNED_ASSET));
    }
    {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(bytes);
        let got = format!("{:x}", h.finalize());
        if !got.eq_ignore_ascii_case(expected_sha.trim()) {
            return Err(eyre!(
                "sha256 mismatch - expected {}, got {}",
                expected_sha,
                got
            ));
        }
    }

    let cursor = io::Cursor::new(bytes);
    let gz = flate2::read::GzDecoder::new(cursor);
    let mut archive = tar::Archive::new(gz);
    archive.unpack(dest_dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        UNPINNED_ASSET, check_and_unpack, install_from, join_check_place, llm_dest,
        private_release_hint,
    };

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

    /// A tarball holding `model.gguf`, a LICENSE and a SOURCE, as
    /// `models-v2` ships.
    fn tarball(model: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let gz = flate2::write::GzEncoder::new(&mut out, flate2::Compression::fast());
            let mut t = tar::Builder::new(gz);
            for (name, data) in [
                ("model.gguf", model),
                ("LICENSE", b"MIT".as_slice()),
                ("SOURCE", b"kludge models-v2".as_slice()),
            ] {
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

    /// A config whose models dir is `dir` (never ~/.kludge) and whose
    /// `[router.local] sha256` is `sha`; model, repo and tag the defaults.
    fn cfg(dir: &Path, sha: &str) -> kludge_config::Config {
        let mut c = kludge_config::Config::default();
        c.router.embeddings.bundled.model_dir = dir.join("models").display().to_string();
        c.router.local.sha256 = sha.into();
        c
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    #[test]
    fn fetch_llm_from_a_local_tarball_installs_and_keeps_the_source() {
        let d = temp("from-tgz");
        let model: Vec<u8> = (0..50_000u32).map(|i| (i % 241) as u8).collect();
        let tgz = tarball(&model);
        let src = d.join("llama3.2-3b-v2.tar.gz");
        std::fs::write(&src, &tgz).unwrap();
        let c = cfg(&d, &sha(&tgz));
        super::fetch_llm(rt().handle(), &c, false, None, std::slice::from_ref(&src)).unwrap();
        let dest = d.join("models/llm/llama3.2-3b-v3");
        assert_eq!(dest, llm_dest(&c, None).unwrap());
        assert_eq!(std::fs::read(dest.join("model.gguf")).unwrap(), model);
        assert_eq!(std::fs::read(dest.join("LICENSE")).unwrap(), b"MIT");
        assert!(dest.join("SOURCE").exists());
        assert_eq!(std::fs::read(&src).unwrap(), tgz, "the source file is kept");
        // Again: already there, nothing done; --force installs again.
        std::fs::write(dest.join("model.gguf"), b"older").unwrap();
        super::fetch_llm(rt().handle(), &c, false, None, std::slice::from_ref(&src)).unwrap();
        assert_eq!(std::fs::read(dest.join("model.gguf")).unwrap(), b"older");
        super::fetch_llm(rt().handle(), &c, true, None, std::slice::from_ref(&src)).unwrap();
        assert_eq!(std::fs::read(dest.join("model.gguf")).unwrap(), model);
        assert!(src.exists());
        // --model names another directory; a missing file is refused.
        super::fetch_llm(
            rt().handle(),
            &c,
            false,
            Some("other".into()),
            std::slice::from_ref(&src),
        )
        .unwrap();
        assert!(d.join("models/llm/other/model.gguf").exists());
        let e =
            super::fetch_llm(rt().handle(), &c, false, None, &[d.join("nope.tar.gz")]).unwrap_err();
        assert!(e.to_string().contains("no such file"), "{e}");
    }

    #[test]
    fn from_with_a_wrong_sha_installs_nothing() {
        let d = temp("from-bad");
        let tgz = tarball(b"GGUF model bytes");
        let src = d.join("llama3.2-3b-v2.tar.gz");
        std::fs::write(&src, &tgz).unwrap();
        let c = cfg(&d, &sha(b"another tarball"));
        let e = super::fetch_llm(rt().handle(), &c, false, None, std::slice::from_ref(&src))
            .unwrap_err();
        assert!(e.to_string().contains("sha256 mismatch"), "{e}");
        let dest = d.join("models/llm/llama3.2-3b-v3");
        let left: Vec<_> = std::fs::read_dir(&dest)
            .map(|r| r.flatten().collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "nothing installed: {left:?}");
        assert_eq!(std::fs::read(&src).unwrap(), tgz, "the source is untouched");
        // The shipped default sha is checked too (a tarball that is not
        // the release's is refused).
        let c = cfg(&d, kludge_config::LOCAL_SHA256);
        assert_eq!(c.router.local, kludge_config::LocalLlmConfig::default());
        let e = super::fetch_llm(rt().handle(), &c, false, None, std::slice::from_ref(&src))
            .unwrap_err();
        assert!(e.to_string().contains(kludge_config::LOCAL_SHA256), "{e}");
        assert!(!dest.join("model.gguf").exists());
    }

    #[test]
    fn from_parts_in_order() {
        let d = temp("from-parts");
        let model: Vec<u8> = (0..40_000u32).map(|i| (i * 13 % 251) as u8).collect();
        let tgz = tarball(&model);
        // Named the way split(1) names them: the gzip magic says tarball.
        let half = tgz.len() / 2;
        let (a, b) = (d.join("xaa"), d.join("xab"));
        std::fs::write(&a, &tgz[..half]).unwrap();
        std::fs::write(&b, &tgz[half..]).unwrap();
        let c = cfg(&d, &sha(&tgz));
        // Out of order: one sha over the join, so a mismatch.
        let e =
            super::fetch_llm(rt().handle(), &c, false, None, &[b.clone(), a.clone()]).unwrap_err();
        assert!(e.to_string().contains("sha256 mismatch"), "{e}");
        super::fetch_llm(rt().handle(), &c, false, None, &[a.clone(), b.clone()]).unwrap();
        let dest = d.join("models/llm/llama3.2-3b-v3");
        assert_eq!(std::fs::read(dest.join("model.gguf")).unwrap(), model);
        assert!(
            a.exists() && b.exists(),
            "the parts on disk are the user's: kept"
        );
        // A bare GGUF in parts is joined into model.gguf.
        let raw = d.join("raw");
        std::fs::create_dir_all(&raw).unwrap();
        let (p, q) = (raw.join("m.gguf.1"), raw.join("m.gguf.2"));
        std::fs::write(&p, &model[..1000]).unwrap();
        std::fs::write(&q, &model[1000..]).unwrap();
        install_from(
            &[p.clone(), q.clone()],
            &sha(&model),
            &raw.join("out"),
            false,
        )
        .unwrap();
        assert_eq!(std::fs::read(raw.join("out/model.gguf")).unwrap(), model);
        assert!(p.exists() && q.exists());
    }

    #[test]
    fn the_closing_line_says_what_happens_next() {
        let mut cfg = kludge_config::EmbeddingsConfig {
            backend: kludge_config::EmbeddingBackend::Bundled,
            model: "bge-small-en-v1.5".into(),
            ..Default::default()
        };
        assert_eq!(
            super::after_fetch_line(true, &cfg, "bge-small-en-v1.5"),
            "the running server picks it up on its next search"
        );
        assert_eq!(
            super::after_fetch_line(false, &cfg, "bge-small-en-v1.5"),
            "the server uses it when it starts"
        );
        assert!(super::after_fetch_line(true, &cfg, "other").contains("model = \"other\""));
        cfg.backend = kludge_config::EmbeddingBackend::Ollama;
        assert!(
            super::after_fetch_line(true, &cfg, "bge-small-en-v1.5")
                .contains("backend = \"bundled\"")
        );
    }

    #[test]
    fn the_args_parse() {
        let a = |s: &str| {
            super::parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
        };
        let got = a("--llm --from x.tar.gz --force").unwrap();
        assert!(got.llm && got.force);
        assert_eq!(got.from, [PathBuf::from("x.tar.gz")]);
        let got = a("--llm --from p1 p2 --model m").unwrap();
        assert_eq!(got.from, [PathBuf::from("p1"), PathBuf::from("p2")]);
        assert_eq!(got.model.as_deref(), Some("m"));
        assert!(a("--llm --from").unwrap_err().contains("needs a file"));
        assert!(a("--from x").unwrap_err().contains("--llm"));
        assert!(a("--bogus").unwrap_err().contains("unknown arg"));
        assert_eq!(a("").unwrap(), super::FetchArgs::default());
    }

    /// The bundled-embedder tarball is unpacked only when its pin matches:
    /// an empty pin and a wrong one unpack nothing; the default pin is set.
    #[test]
    fn the_embedder_tarball_is_unpacked_only_when_pinned() {
        let d = temp("pin");
        let tar = tarball(b"onnx");
        let err = check_and_unpack(&tar, &d, "").unwrap_err().to_string();
        assert_eq!(err, UNPINNED_ASSET);
        assert!(err.contains("release_sha256"));
        let err = check_and_unpack(&tar, &d, &"0".repeat(64))
            .unwrap_err()
            .to_string();
        assert!(err.contains("sha256 mismatch"), "{err}");
        assert!(!d.join("model.gguf").exists(), "nothing unpacked");
        check_and_unpack(&tar, &d, &sha(&tar)).unwrap();
        assert!(d.join("model.gguf").exists());
        assert_eq!(
            kludge_config::BundledEmbedConfig::default().release_sha256,
            kludge_config::BUNDLED_ASSET_SHA256
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_404_names_the_private_release_route() {
        let assets = vec!["llama3.2-3b-v2.tar.gz".to_string()];
        for s in [404, 401, 403] {
            assert_eq!(
                private_release_hint(s, "dhishumb/kludge", "models-v2", &assets).unwrap(),
                "the release may be private: download llama3.2-3b-v2.tar.gz yourself \
                 (gh release download models-v2 -R dhishumb/kludge -p 'llama3.2-3b-v2.tar.gz', \
                 or the release page) and run kludge fetch-models --llm --from llama3.2-3b-v2.tar.gz"
            );
        }
        for s in [200, 500, 502, 302] {
            assert_eq!(private_release_hint(s, "r/x", "t", &assets), None, "{s}");
        }
        let parts = vec!["m.part1".to_string(), "m.part2".to_string()];
        let h = private_release_hint(404, "r/x", "t", &parts).unwrap();
        assert!(
            h.contains("-p 'm.part1' -p 'm.part2'") && h.ends_with("--from m.part1 m.part2"),
            "{h}"
        );
    }
}
