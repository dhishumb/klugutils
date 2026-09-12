//! Shell integration files, written under `~/.pyre/shell/` at daemon start.
//!
//! zsh reads its startup files from `$ZDOTDIR`. pyred points new shells at
//! a shim directory whose files source the user's real ones and then load
//! `pyre.zsh` — so the hooks arrive without touching anyone's dotfiles,
//! the way Ghostty and kitty do it. `PYRE_ZDOTDIR_ORIG` carries the user's
//! own `$ZDOTDIR` (or `$HOME`) into the shim.

use std::path::{Path, PathBuf};

const PYRE_ZSH: &str = include_str!("../shell/pyre.zsh");

/// Each shim file: source the user's file of the same name from the real
/// ZDOTDIR. `.zshrc` additionally loads the integration and points
/// `ZDOTDIR` back at the user's directory so nested shells behave.
const ZSHENV: &str = r#"# pyre ZDOTDIR shim — sources your real .zshenv.
typeset -g _pyre_zdotdir_orig="${PYRE_ZDOTDIR_ORIG:-$HOME}"
[[ -r "$_pyre_zdotdir_orig/.zshenv" ]] && source "$_pyre_zdotdir_orig/.zshenv"
"#;
const ZPROFILE: &str = r#"# pyre ZDOTDIR shim — sources your real .zprofile.
[[ -r "${_pyre_zdotdir_orig:-$HOME}/.zprofile" ]] && source "${_pyre_zdotdir_orig:-$HOME}/.zprofile"
"#;
const ZSHRC: &str = r#"# pyre ZDOTDIR shim — sources your real .zshrc, then pyre's hooks.
ZDOTDIR="${_pyre_zdotdir_orig:-$HOME}"
[[ -r "$ZDOTDIR/.zshrc" ]] && source "$ZDOTDIR/.zshrc"
[[ -r "$PYRE_SHELL_INTEGRATION" ]] && source "$PYRE_SHELL_INTEGRATION"
"#;
const ZLOGIN: &str = r#"# pyre ZDOTDIR shim — sources your real .zlogin.
[[ -r "${_pyre_zdotdir_orig:-$HOME}/.zlogin" ]] && source "${_pyre_zdotdir_orig:-$HOME}/.zlogin"
"#;

/// Where the files live. `None` if there's no home directory.
pub fn dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(Path::new(&home).join(".pyre").join("shell"))
}

/// Write (or refresh) the integration files. Best-effort: on any error we
/// log and shells simply start without integration.
pub fn ensure_files() -> Option<PathBuf> {
    let dir = dir()?;
    let zsh_dir = dir.join("zsh");
    if let Err(e) = std::fs::create_dir_all(&zsh_dir) {
        tracing::warn!(error = %e, ?zsh_dir, "shell integration: create dir failed");
        return None;
    }
    let files: [(&Path, &str); 5] = [
        (Path::new("pyre.zsh"), PYRE_ZSH),
        (Path::new("zsh/.zshenv"), ZSHENV),
        (Path::new("zsh/.zprofile"), ZPROFILE),
        (Path::new("zsh/.zshrc"), ZSHRC),
        (Path::new("zsh/.zlogin"), ZLOGIN),
    ];
    for (rel, body) in files {
        let path = dir.join(rel);
        // Only rewrite when changed so editors watching the dir stay quiet.
        if std::fs::read_to_string(&path).ok().as_deref() == Some(body) {
            continue;
        }
        if let Err(e) = std::fs::write(&path, body) {
            tracing::warn!(error = %e, ?path, "shell integration: write failed");
            return None;
        }
    }
    Some(dir)
}

/// Env for a spawned shell so it picks the shim up. `shell_name` is the
/// basename of the program being started.
pub fn env_for(shell_name: &str) -> Vec<(String, String)> {
    let Some(dir) = dir() else {
        return Vec::new();
    };
    let mut env = vec![(
        "PYRE_SHELL_INTEGRATION".to_string(),
        dir.join("pyre.zsh").to_string_lossy().into_owned(),
    )];
    if shell_name == "zsh" && dir.join("zsh").join(".zshrc").exists() {
        let orig = std::env::var_os("ZDOTDIR")
            .or_else(|| std::env::var_os("HOME"))
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default();
        env.push(("PYRE_ZDOTDIR_ORIG".to_string(), orig));
        env.push((
            "ZDOTDIR".to_string(),
            dir.join("zsh").to_string_lossy().into_owned(),
        ));
    }
    env
}
