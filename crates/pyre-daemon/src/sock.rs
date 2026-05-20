use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

/// Where the daemon socket lives. Prefers $XDG_RUNTIME_DIR, falls back to
/// $HOME/.pyre/run, then /tmp.
pub fn socket_path() -> Result<PathBuf> {
    let dir = if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        PathBuf::from(xdg).join("pyre")
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".pyre").join("run")
    } else {
        PathBuf::from("/tmp").join(format!(
            "pyre-{}",
            std::env::var("USER").unwrap_or_else(|_| "anon".into())
        ))
    };
    fs::create_dir_all(&dir).with_context(|| format!("create_dir_all {dir:?}"))?;
    Ok(dir.join("sock"))
}
