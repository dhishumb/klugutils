use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Where the daemon socket lives: $XDG_RUNTIME_DIR/ply, else the `run`
/// folder in ply's folder (`~/.klugutils/data/ply/run`), then /tmp:
/// [`ply_config::paths::run_dir`].
pub fn socket_path() -> Result<PathBuf> {
    let dir = ply_config::paths::run_dir();
    fs::create_dir_all(&dir).with_context(|| format!("create_dir_all {dir:?}"))?;
    // The socket grants full control of every shell in every session:
    // owner-only directory, and the socket itself is chmod'ed after bind.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir.join("sock"))
}

/// The version file beside `sock` ([`ply_config::paths::version_path`]
/// names the same file for `ply __bridge`).
fn version_path(sock: &Path) -> PathBuf {
    sock.with_file_name("version")
}

/// Say which release this image is, beside the socket: written after the
/// socket is bound (so it is never older than the socket a reader finds)
/// and again by each image a hot-swap execs. Written whole and renamed
/// into place: a reader sees the old line or the new, never half of one.
/// A failure costs remote windows only, so it is a log line.
pub fn publish_version(sock: &Path) {
    let path = version_path(sock);
    let tmp = sock.with_file_name(format!(".version.{}", std::process::id()));
    let line = format!(
        "{} {}\n",
        env!("CARGO_PKG_VERSION"),
        ply_protocol::PROTOCOL_VERSION
    );
    let written = ply_config::private::write(&tmp, line).and_then(|()| fs::rename(&tmp, &path));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        tracing::warn!(error = %e, ?path, "plyd: version file not written; remote windows will refuse this daemon");
    }
}

/// Take the version file away with the socket: no daemon, no release.
pub fn withdraw_version(sock: &Path) {
    let _ = fs::remove_file(version_path(sock));
}
