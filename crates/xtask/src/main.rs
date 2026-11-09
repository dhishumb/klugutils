//! Developer tasks: `cargo xtask bundle [--release]` assembles `bundle/Ermine.app` (macOS) or
//! `bundle/ermine` + CEF runtime (Linux); `cargo xtask keys --pid N KEYS...` posts key
//! events to a running Ermine for tests (macOS, `keys.rs`); `cargo xtask cef-check` compares
//! the CEF in use with the newest builds and crate (`cef_check.rs`, read-only).
//!
//! `cargo xtask` is the alias in `.cargo/config.toml` for `cargo run -p xtask --`. The
//! bundle layout and why the binaries must run from it are in `docs/dev/BUILDING.md`, the
//! key harness in `docs/dev/TESTING.md`, and the crate's place in the workspace in
//! `docs/dev/ARCHITECTURE.md`.

mod cef_check;
// Posting is macOS-only; elsewhere only the tests use the key tables.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod keys;

use anyhow::{Context, Result, bail};
use std::{env, path::PathBuf};

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("bundle") => bundle(args.any(|a| a == "--release")),
        Some("keys") => keys::run(keys::parse_args(args)?),
        Some("cef-check") => cef_check::run(),
        _ => {
            eprintln!(
                "usage: cargo xtask bundle [--release]\n       cargo xtask keys --pid N [--delay MS] [--front] KEYS...\n       cargo xtask cef-check"
            );
            Ok(())
        }
    }
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// Executables besides `ermine` (and the macOS helpers) that ship next to it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const BUNDLED_BINS: [&str; 3] = ["ermine-cli", "ermine-extras", "ermine-example-tabs"];

/// The example RPC scripts and the SDKs they import, `(source, destination)` relative to
/// the repository and to the bundle's plugin directory. Each script looks for its SDK in
/// `../sdks/` (this layout) before `../../sdks/` (the repository's).
#[cfg(any(target_os = "macos", target_os = "linux"))]
const PLUGINS: &[(&str, &str)] = &[
    ("examples/python/tab_search.py", "python/tab_search.py"),
    ("examples/python/pass_fill.py", "python/pass_fill.py"),
    ("examples/node/reader.js", "node/reader.js"),
    ("sdks/python/ermine.py", "sdks/python/ermine.py"),
    ("sdks/node/index.js", "sdks/node/index.js"),
    ("sdks/node/package.json", "sdks/node/package.json"),
];

/// The bundled ermine-extras' commands and default bindings (`ermine-extras --manifest`),
/// written to `dest`: Ermine registers them as placeholders and starts the script on
/// their first use (`ermine_core::ondemand`). It sits with the resources, not with the
/// executables (codesign seals non-code files in `Contents/Resources`).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn write_extras_manifest(extras: &std::path::Path, dest: &std::path::Path) -> Result<()> {
    let out = std::process::Command::new(extras)
        .arg("--manifest")
        .output()
        .context("running ermine-extras --manifest")?;
    if !out.status.success() || out.stdout.is_empty() {
        bail!(
            "ermine-extras --manifest failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::write(dest, &out.stdout).with_context(|| format!("writing {}", dest.display()))
}

/// Copy [`PLUGINS`] into `dest` (replaced as a whole, so a dropped file goes too).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn copy_plugins(root: &std::path::Path, dest: &std::path::Path) -> Result<()> {
    if dest.exists() {
        std::fs::remove_dir_all(dest)?;
    }
    for (from, to) in PLUGINS {
        let to = dest.join(to);
        std::fs::create_dir_all(to.parent().unwrap())?;
        std::fs::copy(root.join(from), &to).with_context(|| format!("copying {from}"))?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn bundle(release: bool) -> Result<()> {
    use cef::build_util::mac::{BundleInfo, bundle};
    use std::process::Command;

    let root = workspace_root();
    let profile = if release { "release" } else { "debug" };
    let mut cmd = Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    cmd.current_dir(&root).args([
        "build",
        "-p",
        "ermine-app",
        "--bin",
        "ermine",
        "--bin",
        "ermine-helper",
        "-p",
        "ermine-cli",
        "--bin",
        "ermine-cli",
        "-p",
        "ermine-extras",
        "--bin",
        "ermine-extras",
        "-p",
        "ermine-example-tabs",
        "--bin",
        "ermine-example-tabs",
    ]);
    if release {
        cmd.arg("--release");
    }
    if !cmd.status()?.success() {
        bail!("cargo build failed");
    }

    let target_path = root.join("target").join(profile);
    let app_dir = root.join("bundle");
    std::fs::create_dir_all(&app_dir)?;
    let info = BundleInfo::new(
        "Ermine",
        "com.dhishumb.ermine",
        "Ermine",
        "en",
        semver::Version::parse(env!("CARGO_PKG_VERSION"))?,
    );
    // cef names the bundle after the executable (`ermine.app`); the helpers inside keep that
    // name (`ermine Helper.app`, which CEF derives from the executable name), but the app itself
    // is `Ermine.app` for the Dock and /Applications.
    // `assets/mac/ermine.icns` becomes CFBundleIconFile (cef looks for <resources>/mac/<exe>.icns).
    let app = bundle(
        &app_dir,
        &target_path,
        "ermine",
        "ermine-helper",
        Some(root.join("assets")),
        info,
    )
    .context("assembling app bundle")?;
    // Two-step rename: on a case-insensitive filesystem `ermine.app` and `Ermine.app` are the
    // same entry, so "remove the old, then rename" would delete the bundle just built.
    let final_app = app_dir.join("Ermine.app");
    let staging = app_dir.join(".Ermine.app.staging");
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    std::fs::rename(&app, &staging)?;
    if final_app.exists() {
        std::fs::remove_dir_all(&final_app)?;
    }
    std::fs::rename(&staging, &final_app)?;
    browser_plist(&final_app.join("Contents").join("Info.plist"))?;
    // The RPC client ships inside the bundle (install.sh puts a launcher on PATH), and so
    // do ermine-extras, which Ermine starts on first use (`extras.enabled`, its manifest in
    // Resources), and the plugins config.toml's commented `startup` lines name
    // (`copy_plugins`).
    for bin in BUNDLED_BINS {
        std::fs::copy(
            target_path.join(bin),
            final_app.join("Contents").join("MacOS").join(bin),
        )
        .with_context(|| format!("copying {bin}"))?;
    }
    copy_plugins(
        &root,
        &final_app.join("Contents").join("Resources").join("plugins"),
    )?;
    write_extras_manifest(
        &target_path.join("ermine-extras"),
        &final_app
            .join("Contents")
            .join("Resources")
            .join("ermine-extras.json"),
    )?;
    println!("bundle ready: {}", final_app.display());
    Ok(())
}

/// Info.plist keys cef's bundler does not write: the URL schemes and document types that
/// make macOS list Ermine as a web browser (System Settings > Default web browser, links
/// from other apps), and usage texts for the camera/microphone TCC dialogs (cef writes the
/// executable name). Screen recording has no usage key.
#[cfg(target_os = "macos")]
fn browser_plist(plist: &std::path::Path) -> Result<()> {
    const KEYS: &[(&str, &str, &str)] = &[
        (
            "CFBundleURLTypes",
            "-json",
            r#"[{"CFBundleURLName":"Web site URL","CFBundleURLSchemes":["http","https"]}]"#,
        ),
        (
            "CFBundleDocumentTypes",
            "-json",
            r#"[{"CFBundleTypeName":"HTML document","CFBundleTypeRole":"Viewer","LSHandlerRank":"Default","LSItemContentTypes":["public.html","public.xhtml"]},{"CFBundleTypeName":"PDF document","CFBundleTypeRole":"Viewer","LSHandlerRank":"Alternate","LSItemContentTypes":["com.adobe.pdf"]}]"#,
        ),
        (
            "NSCameraUsageDescription",
            "-string",
            "Websites you allow can use the camera.",
        ),
        (
            "NSMicrophoneUsageDescription",
            "-string",
            "Websites you allow can use the microphone.",
        ),
    ];
    for (key, kind, value) in KEYS {
        let status = std::process::Command::new("plutil")
            .args(["-replace", key, kind, value])
            .arg(plist)
            .status()
            .context("running plutil")?;
        if !status.success() {
            bail!("plutil -replace {key} {} failed", plist.display());
        }
    }
    Ok(())
}

/// Linux: copy libcef.so, resources and locales next to the executable into `bundle/`.
/// The binary carries an `$ORIGIN` rpath, so `bundle/ermine` runs without LD_LIBRARY_PATH.
#[cfg(target_os = "linux")]
fn bundle(release: bool) -> Result<()> {
    use std::process::Command;

    let root = workspace_root();
    let profile = if release { "release" } else { "debug" };
    let mut cmd = Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    cmd.current_dir(&root).args([
        "build",
        "-p",
        "ermine-app",
        "--bin",
        "ermine",
        "-p",
        "ermine-cli",
        "--bin",
        "ermine-cli",
        "-p",
        "ermine-extras",
        "--bin",
        "ermine-extras",
        "-p",
        "ermine-example-tabs",
        "--bin",
        "ermine-example-tabs",
    ]);
    if release {
        cmd.arg("--release");
    }
    if !cmd.status()?.success() {
        bail!("cargo build failed");
    }
    let app_dir = root.join("bundle");
    std::fs::create_dir_all(&app_dir)?;
    let exe =
        cef::build_util::linux::bundle(&app_dir, &root.join("target").join(profile), "ermine")
            .map_err(|e| anyhow::anyhow!("{e}"))
            .context("assembling bundle")?;
    for bin in BUNDLED_BINS {
        std::fs::copy(
            root.join("target").join(profile).join(bin),
            app_dir.join(bin),
        )
        .with_context(|| format!("copying {bin}"))?;
    }
    copy_plugins(&root, &app_dir.join("plugins"))?;
    write_extras_manifest(
        &root.join("target").join(profile).join("ermine-extras"),
        &app_dir.join("ermine-extras.json"),
    )?;
    std::fs::copy(
        root.join("assets").join("ermine.png"),
        app_dir.join("ermine.png"),
    )
    .context("copying the icon")?;
    // The CEF distribution ships libcef.so with debug symbols (1.4 GB); CEF's own packaging
    // advice is to strip it (about 250 MB). Build files that rode along are not needed either.
    if release {
        let libcef = app_dir.join("libcef.so");
        let status = Command::new("strip")
            .arg(&libcef)
            .status()
            .context("running strip")?;
        if !status.success() {
            bail!("strip {} failed", libcef.display());
        }
    }
    for junk in ["CMakeLists.txt", "archive.json"] {
        let _ = std::fs::remove_file(app_dir.join(junk));
    }
    println!("bundle ready: {}", exe.display());
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn bundle(_release: bool) -> Result<()> {
    bail!("bundle is not supported on this platform yet")
}
