//! All Hoarder data files live under `~/.hoarder/`.
//!
//! `migrate_legacy()` runs once at startup and copies any pre-existing files
//! from the old `~/Library/Application Support/Hoarder/` location.

use std::path::PathBuf;

/// Returns `~/.hoarder/`, creating it if missing.
pub fn dir() -> Option<PathBuf> {
    let home = directories::BaseDirs::new()?.home_dir().to_path_buf();
    let dir = home.join(".hoarder");
    let _ = std::fs::create_dir_all(&dir);
    Some(dir)
}

/// Returns `~/.hoarder/<name>` (parent dir auto-created).
pub fn file(name: &str) -> Option<PathBuf> {
    Some(dir()?.join(name))
}

/// One-time copy from the pre-v0.1 location (used by builds where files lived
/// in `~/Library/Application Support/Hoarder/`). Idempotent — only copies files
/// that don't already exist in the new location.
pub fn migrate_legacy() {
    let Some(new_dir) = dir() else {
        return;
    };
    let Some(project_dirs) = directories::ProjectDirs::from("", "", "Hoarder") else {
        return;
    };
    let old_dir = project_dirs.config_dir().to_path_buf();
    if old_dir == new_dir || !old_dir.exists() {
        return;
    }
    for name in [
        "config.json",
        "permanent.json",
        "history.json",
        "secrets.json",
    ] {
        let old = old_dir.join(name);
        let new = new_dir.join(name);
        if old.exists() && !new.exists() {
            match std::fs::copy(&old, &new) {
                Ok(_) => eprintln!("hoarder: migrated {name} → {}", new.display()),
                Err(e) => eprintln!("hoarder: failed to migrate {name}: {e}"),
            }
        }
    }
}
