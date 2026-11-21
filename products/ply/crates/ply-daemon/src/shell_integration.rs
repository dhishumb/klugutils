//! Shell integration files, written under `shell/` in ply's folder
//! (`~/.klugutils/data/ply` once migrated, else `~/.ply`) at daemon start.
//! A shell started before a migrate keeps its `~/.ply/shell` paths; the
//! migrate's `~/.ply` symlink keeps them working.
//!
//! zsh reads its startup files from `$ZDOTDIR`. plyd points new shells at
//! a shim directory whose files source the user's real ones and then load
//! `ply.zsh` — so the hooks arrive without touching anyone's dotfiles,
//! the way Ghostty and kitty do it. `PLY_ZDOTDIR_ORIG` carries the user's
//! own `$ZDOTDIR` (or `$HOME`) into the shim.

use std::path::{Path, PathBuf};

const PLY_ZSH: &str = include_str!("../shell/ply.zsh");

/// Each shim file: source the user's file of the same name from the real
/// ZDOTDIR. `.zshrc` additionally loads the integration and points
/// `ZDOTDIR` back at the user's directory so nested shells behave.
const ZSHENV: &str = r#"# ply ZDOTDIR shim — sources your real .zshenv.
typeset -g _ply_zdotdir_orig="${PLY_ZDOTDIR_ORIG:-$HOME}"
[[ -r "$_ply_zdotdir_orig/.zshenv" ]] && source "$_ply_zdotdir_orig/.zshenv"
"#;
const ZPROFILE: &str = r#"# ply ZDOTDIR shim — sources your real .zprofile.
[[ -r "${_ply_zdotdir_orig:-$HOME}/.zprofile" ]] && source "${_ply_zdotdir_orig:-$HOME}/.zprofile"
"#;
const ZSHRC: &str = r#"# ply ZDOTDIR shim — sources your real .zshrc, then ply's hooks.
ZDOTDIR="${_ply_zdotdir_orig:-$HOME}"
[[ -r "$ZDOTDIR/.zshrc" ]] && source "$ZDOTDIR/.zshrc"
[[ -r "$PLY_SHELL_INTEGRATION" ]] && source "$PLY_SHELL_INTEGRATION"
"#;
const ZLOGIN: &str = r#"# ply ZDOTDIR shim — sources your real .zlogin.
[[ -r "${_ply_zdotdir_orig:-$HOME}/.zlogin" ]] && source "${_ply_zdotdir_orig:-$HOME}/.zlogin"
"#;

/// Where the files live. `None` if there's no home directory.
pub fn dir() -> Option<PathBuf> {
    Some(ply_config::paths::home()?.join("shell"))
}

/// Write (or refresh) the integration files. Best-effort: on any error we
/// log and shells simply start without integration.
pub fn ensure_files() -> Option<PathBuf> {
    let dir = dir()?;
    let zsh_dir = dir.join("zsh");
    if let Err(e) = ply_config::private::create_dir(&dir)
        .and_then(|_| ply_config::private::create_dir(&zsh_dir))
    {
        tracing::warn!(error = %e, ?zsh_dir, "shell integration: create dir failed");
        return None;
    }
    let files: [(&Path, &str); 5] = [
        (Path::new("ply.zsh"), PLY_ZSH),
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
        if let Err(e) = ply_config::private::write(&path, body) {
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
        "PLY_SHELL_INTEGRATION".to_string(),
        dir.join("ply.zsh").to_string_lossy().into_owned(),
    )];
    if shell_name == "zsh" && dir.join("zsh").join(".zshrc").exists() {
        let orig = std::env::var_os("ZDOTDIR")
            .or_else(|| std::env::var_os("HOME"))
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default();
        env.push(("PLY_ZDOTDIR_ORIG".to_string(), orig));
        env.push((
            "ZDOTDIR".to_string(),
            dir.join("zsh").to_string_lossy().into_owned(),
        ));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::PLY_ZSH;
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    use std::io::{Read, Write};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// The machine's zsh, or `None` (and the test passes vacuously) where
    /// there isn't one — Linux CI images often ship without it.
    fn zsh() -> Option<&'static str> {
        ["/bin/zsh", "/usr/bin/zsh", "/opt/homebrew/bin/zsh"]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists())
    }

    /// A scratch ZDOTDIR whose `.zshrc` loads only ply.zsh: none of the
    /// user's rc files (`-d` skips the global ones), so the test sees
    /// exactly what the integration emits.
    fn scratch_zdotdir() -> tempfile::TempDir {
        let dir = tempfile::Builder::new()
            .prefix(&format!("p{}sz", std::process::id()))
            .tempdir_in("/tmp")
            .unwrap();
        std::fs::write(dir.path().join("ply.zsh"), PLY_ZSH).unwrap();
        std::fs::write(
            dir.path().join(".zshrc"),
            "PS1='%# '\nsource \"$ZDOTDIR/ply.zsh\"\n",
        )
        .unwrap();
        dir
    }

    /// The encoder on its own: everything that could end or split the
    /// OSC (ESC, BEL, `;`) and everything outside printable ASCII goes
    /// out as `%XX` bytes.
    #[test]
    fn zsh_urlencode_escapes_osc_breakers_and_utf8() {
        let Some(zsh) = zsh() else { return };
        let dir = scratch_zdotdir();
        let out = std::process::Command::new(zsh)
            .args(["-d", "-f", "-i", "-c"])
            .arg(format!(
                "source {}/ply.zsh >/dev/null; _ply_urlencode $'a\\e;b\\a%\\x01\\u00e9 c/d'; print -rn -- $REPLY",
                dir.path().display()
            ))
            .env("PLY", "1")
            .env("LANG", "en_US.UTF-8")
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "a%1B%3Bb%07%25%01%C3%A9%20c/d"
        );
    }

    /// A real interactive zsh under a PTY: preexec reports the typed
    /// command line, encoded, on `133;C`.
    #[test]
    fn zsh_preexec_reports_the_command_line() {
        let Some(zsh) = zsh() else { return };
        let dir = scratch_zdotdir();
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 120,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut cmd = CommandBuilder::new(zsh);
        cmd.args(["-d", "-i"]);
        cmd.env_clear();
        cmd.env("PATH", "/usr/bin:/bin");
        cmd.env("HOME", dir.path());
        cmd.env("ZDOTDIR", dir.path());
        cmd.env("TERM", "xterm-256color");
        cmd.env("LANG", "en_US.UTF-8");
        cmd.env("PLY", "1");
        let mut child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut writer = pair.master.take_writer().unwrap();
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut seen: Vec<u8> = Vec::new();
        let wait_for = |needle: &[u8], seen: &mut Vec<u8>| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !seen.windows(needle.len()).any(|w| w == needle) {
                let left = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(left) {
                    Ok(chunk) => seen.extend_from_slice(&chunk),
                    Err(_) => panic!(
                        "timed out waiting for {:?}; got {:?}",
                        String::from_utf8_lossy(needle),
                        String::from_utf8_lossy(seen)
                    ),
                }
            }
        };
        // Type only once the first prompt is up, so zle owns the input.
        wait_for(b"\x1b]133;A", &mut seen);
        writer.write_all(b"echo 'a b'; false\r").unwrap();
        writer.write_all("echo \u{e9}\r".as_bytes()).unwrap();
        // Only the output has PLYDONE; the echoed line has its pieces.
        writer.write_all(b"printf 'PLY%s\\n' DONE\r").unwrap();
        wait_for(b"PLYDONE", &mut seen);
        let _ = child.kill();
        let text = String::from_utf8_lossy(&seen);
        assert!(
            text.contains("\x1b]133;C;cmdline_url=echo%20%27a%20b%27%3B%20false\x1b\\"),
            "{text:?}"
        );
        assert!(text.contains("\x1b]133;D;1\x1b\\"), "{text:?}");
        assert!(
            text.contains("\x1b]133;C;cmdline_url=echo%20%C3%A9\x1b\\"),
            "{text:?}"
        );
        assert!(
            text.contains("\x1b]133;C;cmdline_url=printf%20%27PLY%25s%5Cn%27%20DONE\x1b\\"),
            "{text:?}"
        );
    }
}
