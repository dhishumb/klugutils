use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

/// Where the daemon socket lives: $XDG_RUNTIME_DIR/ply, else the `run`
/// folder in ply's folder (`~/.klugutils/data/ply/run` once migrated, else
/// `~/.ply/run`), then /tmp: [`ply_config::paths::run_dir`].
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
