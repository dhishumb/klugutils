//! Installing the shell integration: one marked block in the shell's rc
//! file (`${ZDOTDIR:-$HOME}/.zshrc`, `~/.bashrc`) that loads
//! `earwig shell-init <shell> --default-on` ([`super::shell`]) in every
//! new interactive shell. No sudo; `earwig install --shell-only` and the
//! window's "Install shell integration" do this, `earwig uninstall
//! --shell-only` and "Remove" undo it.
//!
//! The block is delimited by [`BEGIN`] and [`END`] comment lines and
//! starts with an empty line:
//!
//! ```text
//!
//! # >>> earwig shell integration >>>
//! # Follows earwig's "HTTPS proxy for my shells" toggle at each prompt ...
//! if command -v earwig >/dev/null 2>&1; then _earwig_init="$(earwig shell-init zsh --default-on 2>/dev/null)" && case "$_earwig_init" in '# earwig shell integration'*) eval "$_earwig_init" ;; esac; unset _earwig_init; fi
//! # <<< earwig shell integration <<<
//! ```
//!
//! - **Idempotent**: installing again replaces the block in place (and
//!   changes nothing when it is the same); there is never a second one.
//! - **Exact removal**: removing takes out the block and the newline that
//!   was added before it, so a file installed into and then removed from is
//!   byte-identical to what it was. Nothing outside the markers is touched.
//! - **Safe writes**: the new text goes to a temporary file next to the
//!   rc file, gets the rc file's permissions and is renamed over it. A
//!   symlinked rc file (dotfile managers) is resolved and its target is
//!   edited; the link stays a link. A dangling link, or a begin marker
//!   without an end marker, is an error and nothing is written.
//!
//! The functions take explicit paths ([`RcEnv`]) so tests and installers
//! can point them at a temporary HOME.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::shell::Shell;

/// First line of the block.
pub const BEGIN: &str = "# >>> earwig shell integration >>>";
/// Last line of the block.
pub const END: &str = "# <<< earwig shell integration <<<";

/// Where rc files are: the home directory and zsh's `$ZDOTDIR`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RcEnv {
    pub home: PathBuf,
    /// `$ZDOTDIR` when set and not empty (zsh reads `.zshrc` there).
    pub zdotdir: Option<PathBuf>,
}

impl RcEnv {
    /// From `$HOME` and `$ZDOTDIR`. `None` without a `$HOME`.
    pub fn from_env() -> Option<RcEnv> {
        let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
        Some(RcEnv {
            home: PathBuf::from(home),
            zdotdir: std::env::var_os("ZDOTDIR")
                .filter(|d| !d.is_empty())
                .map(PathBuf::from),
        })
    }

    /// The rc file `shell` reads: `${ZDOTDIR:-$HOME}/.zshrc`,
    /// `$HOME/.bashrc`.
    pub fn rc_path(&self, shell: Shell) -> PathBuf {
        match shell {
            Shell::Zsh => self.zdotdir.as_ref().unwrap_or(&self.home).join(".zshrc"),
            Shell::Bash => self.home.join(".bashrc"),
        }
    }

    /// The shells to install for when none is named: zsh always (macOS's
    /// default shell; its rc file is created if missing), bash when
    /// `~/.bashrc` exists (earwig does not create one).
    pub fn default_shells(&self) -> Vec<Shell> {
        let mut v = vec![Shell::Zsh];
        if fs::symlink_metadata(self.rc_path(Shell::Bash)).is_ok() {
            v.push(Shell::Bash);
        }
        v
    }
}

/// Single-quote `s` for zsh and bash.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// What every `shell-init` answer starts with; the block evaluates
/// nothing else.
pub const INIT_HEADER: &str = "# earwig shell integration";

/// The block for `shell`, naming earwig as `earwig` (a command on
/// `$PATH`, checked with `command -v`) or an absolute path (checked with
/// `[ -x ]`). Starts with `\n` and ends with `\n`. A shell never breaks
/// on earwig's account: when earwig is missing the block does nothing;
/// when it fails, prints an error or prints anything that is not its
/// shell code (a broken or replaced binary), nothing is evaluated and
/// nothing is shown (its stderr is dropped).
pub fn block(shell: Shell, earwig: &str) -> String {
    let init = format!("shell-init {} --default-on", shell.name());
    let guarded = |cmd: &str| {
        format!(
            "_earwig_init=\"$({cmd} {init} 2>/dev/null)\" && case \"$_earwig_init\" in '{INIT_HEADER}'*) eval \"$_earwig_init\" ;; esac; unset _earwig_init"
        )
    };
    let line = if earwig == "earwig" || earwig.is_empty() {
        format!(
            "if command -v earwig >/dev/null 2>&1; then {}; fi",
            guarded("earwig")
        )
    } else {
        let q = quote(earwig);
        format!("if [ -x {q} ]; then {}; fi", guarded(&q))
    };
    format!(
        "\n{BEGIN}\n\
         # Follows earwig's \"HTTPS proxy for my shells\" toggle (the window, or\n\
         # `earwig proxy on|off`) at each prompt. Added by `earwig install`;\n\
         # `earwig uninstall --shell-only` removes this block.\n\
         {line}\n\
         {END}\n"
    )
}

/// Byte range of the block in `text`, including the newline before the
/// begin marker (the one [`with_block`] adds) and the end marker's own.
/// `Ok(None)` when there is none; an error for a begin marker without an
/// end marker, or more than one block.
pub fn find_block(text: &str) -> Result<Option<std::ops::Range<usize>>, String> {
    let line_at = |marker: &str, from: usize| -> Option<usize> {
        let mut i = from;
        while let Some(off) = text[i..].find(marker) {
            let at = i + off;
            let starts = at == 0 || text.as_bytes()[at - 1] == b'\n';
            let after = at + marker.len();
            let ends = after == text.len()
                || text.as_bytes()[after] == b'\n'
                || text[after..].starts_with("\r\n");
            if starts && ends {
                return Some(at);
            }
            i = at + marker.len();
        }
        None
    };
    let Some(b) = line_at(BEGIN, 0) else {
        return match line_at(END, 0) {
            Some(_) => Err(format!("an end marker ({END}) without a begin marker")),
            None => Ok(None),
        };
    };
    let Some(e) = line_at(END, b + BEGIN.len()) else {
        return Err(format!(
            "a begin marker ({BEGIN}) without an end marker; fix the file by hand"
        ));
    };
    let mut end = e + END.len();
    if text[end..].starts_with("\r\n") {
        end += 2;
    } else if end < text.len() {
        end += 1;
    }
    if line_at(BEGIN, end).is_some() {
        return Err("more than one earwig block; fix the file by hand".into());
    }
    Ok(Some(b.saturating_sub(1)..end))
}

/// `text` with `block` in it: the existing block replaced in place, else
/// `block` appended (its leading newline ends a last line that has none).
pub fn with_block(text: &str, block: &str) -> Result<String, String> {
    Ok(match find_block(text)? {
        Some(r) => format!("{}{block}{}", &text[..r.start], &text[r.end..]),
        None => format!("{text}{block}"),
    })
}

/// `text` without the block (unchanged when there is none).
pub fn without_block(text: &str) -> Result<String, String> {
    Ok(match find_block(text)? {
        Some(r) => format!("{}{}", &text[..r.start], &text[r.end..]),
        None => text.to_string(),
    })
}

/// The block between the markers, for comparing.
fn block_in(text: &str) -> Result<Option<&str>, String> {
    Ok(find_block(text)?.map(|r| &text[r]))
}

/// What one rc file has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct RcStatus {
    /// `zsh` or `bash`.
    pub shell: &'static str,
    /// The rc file as named (`~/.zshrc`, maybe a symlink).
    pub path: PathBuf,
    /// The file that is edited (the symlink's target), when it exists.
    pub target: Option<PathBuf>,
    pub exists: bool,
    /// The block is there.
    pub installed: bool,
    /// The block is exactly what installing now would write (same earwig
    /// path, same version of the block).
    pub current: bool,
    /// Why the file cannot be read or edited (a dangling symlink, a
    /// broken block, permissions).
    pub error: Option<String>,
}

/// Resolve `path` to the file to read and write: itself, or a symlink's
/// final target. `Ok(None)` when nothing is there.
fn resolve(path: &Path) -> Result<Option<PathBuf>, String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
        Ok(m) if m.file_type().is_symlink() => match fs::canonicalize(path) {
            Ok(t) => Ok(Some(t)),
            Err(_) => Err(format!(
                "{} is a symlink to a file that does not exist",
                path.display()
            )),
        },
        Ok(m) if m.file_type().is_file() => Ok(Some(path.to_path_buf())),
        Ok(_) => Err(format!("{} is not a regular file", path.display())),
    }
}

/// The state of `shell`'s rc file at `path`, compared with the block for
/// `earwig`.
pub fn rc_status(shell: Shell, path: &Path, earwig: &str) -> RcStatus {
    let mut st = RcStatus {
        shell: shell.name(),
        path: path.to_path_buf(),
        target: None,
        exists: false,
        installed: false,
        current: false,
        error: None,
    };
    let target = match resolve(path) {
        Ok(Some(t)) => t,
        Ok(None) => return st,
        Err(e) => {
            st.error = Some(e);
            return st;
        }
    };
    st.exists = true;
    st.target = Some(target.clone());
    match fs::read_to_string(&target) {
        Ok(text) => match block_in(&text) {
            Ok(Some(b)) => {
                st.installed = true;
                st.current = b == block(shell, earwig);
            }
            Ok(None) => {}
            Err(e) => st.error = Some(e),
        },
        Err(e) => st.error = Some(format!("cannot read {}: {e}", target.display())),
    }
    st
}

/// What [`install`] or [`remove`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RcChange {
    /// The block was added (the file was created if it did not exist).
    Added,
    /// An older block was replaced.
    Updated,
    /// The block was already there as it would be written.
    Unchanged,
    /// The block was taken out.
    Removed,
    /// There was no block to take out.
    NotPresent,
}

/// One rc file's result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct RcResult {
    pub shell: &'static str,
    /// The rc file as named.
    pub path: PathBuf,
    /// The file actually written (a symlink's target).
    pub target: PathBuf,
    pub change: RcChange,
}

/// Write `text` to `target` atomically: a new file in the same directory
/// with `mode`, synced, renamed over `target`.
fn write_atomic(target: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    let dir = target.parent().unwrap_or(Path::new("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rc".into());
    let tmp = dir.join(format!(
        ".{name}.earwig-{}-{}.tmp",
        std::process::id(),
        crate::model::now_ms()
    ));
    let write = || -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        // The umask does not apply to an explicit chmod: the result has
        // exactly the original file's permission bits.
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        fs::rename(&tmp, target)
    };
    let r = write();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

fn io_err(e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(e.to_string())
}

/// The text `install` would write to `path` and the file it would write
/// to, without writing (`--dry-run`).
pub fn plan_install(shell: Shell, path: &Path, earwig: &str) -> std::io::Result<(PathBuf, String)> {
    let target = resolve(path).map_err(io_err)?;
    let text = match &target {
        Some(t) => fs::read_to_string(t)?,
        None => String::new(),
    };
    let new = with_block(&text, &block(shell, earwig)).map_err(io_err)?;
    Ok((target.unwrap_or_else(|| path.to_path_buf()), new))
}

/// Add (or update) the block in `shell`'s rc file at `path`. Creates the
/// file (mode 0644) when it does not exist.
pub fn install(shell: Shell, path: &Path, earwig: &str) -> std::io::Result<RcResult> {
    let target = resolve(path).map_err(io_err)?;
    let (text, mode) = match &target {
        Some(t) => (
            fs::read_to_string(t)?,
            fs::metadata(t)?.permissions().mode() & 0o7777,
        ),
        None => (String::new(), 0o644),
    };
    let had = find_block(&text).map_err(io_err)?.is_some();
    let new = with_block(&text, &block(shell, earwig)).map_err(io_err)?;
    let target = target.unwrap_or_else(|| path.to_path_buf());
    let change = if new == text {
        RcChange::Unchanged
    } else {
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir)?;
        }
        write_atomic(&target, &new, mode)?;
        if had {
            RcChange::Updated
        } else {
            RcChange::Added
        }
    };
    Ok(RcResult {
        shell: shell.name(),
        path: path.to_path_buf(),
        target,
        change,
    })
}

/// Take the block out of `shell`'s rc file at `path`, leaving every other
/// byte as it was. A missing file, or one without the block, is left
/// alone (`NotPresent`).
pub fn remove(shell: Shell, path: &Path) -> std::io::Result<RcResult> {
    let not_present = |target: PathBuf| RcResult {
        shell: shell.name(),
        path: path.to_path_buf(),
        target,
        change: RcChange::NotPresent,
    };
    let Some(target) = resolve(path).map_err(io_err)? else {
        return Ok(not_present(path.to_path_buf()));
    };
    let text = fs::read_to_string(&target)?;
    if find_block(&text).map_err(io_err)?.is_none() {
        return Ok(not_present(target));
    }
    let new = without_block(&text).map_err(io_err)?;
    let mode = fs::metadata(&target)?.permissions().mode() & 0o7777;
    write_atomic(&target, &new, mode)?;
    Ok(RcResult {
        shell: shell.name(),
        path: path.to_path_buf(),
        target,
        change: RcChange::Removed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Tmp(PathBuf);

    impl Tmp {
        fn new(name: &str) -> Tmp {
            static N: AtomicU64 = AtomicU64::new(0);
            let p = std::env::temp_dir().join(format!(
                "earwig-rc-test-{}-{name}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_block_round_trips_byte_for_byte() {
        let b = block(Shell::Zsh, "earwig");
        assert!(b.starts_with("\n# >>> earwig shell integration >>>\n"));
        assert!(b.ends_with("# <<< earwig shell integration <<<\n"));
        assert!(b.contains("_earwig_init=\"$(earwig shell-init zsh --default-on 2>/dev/null)\""));
        assert!(b.contains("'# earwig shell integration'*) eval \"$_earwig_init\""));
        for original in [
            "",
            "export A=1\n",
            "export A=1",
            "a\n\n\nb\n",
            "# >>> conda initialize >>>\nconda stuff\n# <<< conda initialize <<<\n",
            "unicode é ✓\r\nwindows lines\r\n",
        ] {
            let with = with_block(original, &b).unwrap();
            assert_eq!(find_block(&with).unwrap().map(|r| &with[r]), Some(&b[..]));
            // Installing again changes nothing.
            assert_eq!(with_block(&with, &b).unwrap(), with);
            assert_eq!(without_block(&with).unwrap(), original, "{original:?}");
            // An updated block replaces the old one in place.
            let b2 = block(Shell::Zsh, "/opt/earwig/bin/earwig");
            let updated = with_block(&with, &b2).unwrap();
            assert_eq!(updated.matches(BEGIN).count(), 1);
            assert_eq!(without_block(&updated).unwrap(), original);
        }
        // Text after the block (the user added lines later) stays.
        let with = format!("{}alias x=y\n", with_block("a\n", &b).unwrap());
        assert_eq!(without_block(&with).unwrap(), "a\nalias x=y\n");
        // A path is quoted and checked with -x.
        let p = block(Shell::Bash, "/Users/me/my tools/earwig");
        assert!(p.contains("if [ -x '/Users/me/my tools/earwig' ]; then _earwig_init=\"$('/Users/me/my tools/earwig' shell-init bash --default-on 2>/dev/null)\" && case \"$_earwig_init\" in '# earwig shell integration'*) eval \"$_earwig_init\" ;; esac; unset _earwig_init; fi"), "{p}");
        // What the block evaluates is what shell-init prints.
        for sh in [Shell::Zsh, Shell::Bash] {
            let code = super::super::shell::shell_init(sh, &Default::default());
            assert!(code.starts_with(INIT_HEADER), "{sh:?}");
        }
    }

    #[test]
    fn broken_markers_are_errors_not_guesses() {
        assert!(find_block(&format!("a\n{BEGIN}\nb\n")).is_err());
        assert!(find_block(&format!("a\n{END}\nb\n")).is_err());
        let b = block(Shell::Zsh, "earwig");
        assert!(find_block(&format!("{b}{b}")).is_err());
        // A marker that is not a whole line is not a marker.
        assert_eq!(find_block(&format!("echo '{BEGIN}'\n")).unwrap(), None);
        assert!(with_block(&format!("{BEGIN}\n"), &b).is_err());
    }

    #[test]
    fn install_and_remove_keep_the_file_its_mode_and_its_symlink() {
        let t = Tmp::new("files");
        let env = RcEnv {
            home: t.0.join("home"),
            zdotdir: Some(t.0.join("zdot")),
        };
        assert_eq!(env.rc_path(Shell::Zsh), t.0.join("zdot/.zshrc"));
        assert_eq!(env.rc_path(Shell::Bash), t.0.join("home/.bashrc"));
        assert_eq!(env.default_shells(), vec![Shell::Zsh]);

        // A missing file is created with the block; removing leaves it empty.
        let zshrc = env.rc_path(Shell::Zsh);
        let st = rc_status(Shell::Zsh, &zshrc, "earwig");
        assert!(!st.exists && !st.installed && st.error.is_none());
        let r = install(Shell::Zsh, &zshrc, "earwig").unwrap();
        assert_eq!(r.change, RcChange::Added);
        assert_eq!(
            fs::metadata(&zshrc).unwrap().permissions().mode() & 0o777,
            0o644
        );
        let st = rc_status(Shell::Zsh, &zshrc, "earwig");
        assert!(st.installed && st.current);
        assert!(!rc_status(Shell::Zsh, &zshrc, "/other/earwig").current);
        assert_eq!(
            install(Shell::Zsh, &zshrc, "earwig").unwrap().change,
            RcChange::Unchanged
        );
        assert_eq!(
            remove(Shell::Zsh, &zshrc).unwrap().change,
            RcChange::Removed
        );
        assert_eq!(fs::read_to_string(&zshrc).unwrap(), "");
        assert_eq!(
            remove(Shell::Zsh, &zshrc).unwrap().change,
            RcChange::NotPresent
        );

        // A symlinked bashrc with mode 0600 and no final newline.
        let dotfiles = t.0.join("dotfiles");
        fs::create_dir_all(&dotfiles).unwrap();
        fs::create_dir_all(&env.home).unwrap();
        let real = dotfiles.join("bashrc");
        let original = "export PS1='$ '\nalias ll='ls -l'";
        fs::write(&real, original).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        let link = env.rc_path(Shell::Bash);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(env.default_shells(), vec![Shell::Zsh, Shell::Bash]);
        let (would, text) = plan_install(Shell::Bash, &link, "earwig").unwrap();
        assert_eq!(would, real.canonicalize().unwrap());
        assert_eq!(fs::read_to_string(&real).unwrap(), original, "dry run");
        let r = install(Shell::Bash, &link, "earwig").unwrap();
        assert_eq!(r.change, RcChange::Added);
        assert_eq!(r.target, real.canonicalize().unwrap());
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&real).unwrap(), text);
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // No temp files left next to it.
        assert_eq!(fs::read_dir(&dotfiles).unwrap().count(), 1);
        remove(Shell::Bash, &link).unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), original);
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // A dangling symlink is an error and nothing is created.
        let dangling = t.0.join("home/.dangling");
        std::os::unix::fs::symlink(t.0.join("nowhere"), &dangling).unwrap();
        assert!(install(Shell::Zsh, &dangling, "earwig").is_err());
        assert!(!t.0.join("nowhere").exists());
        assert!(rc_status(Shell::Zsh, &dangling, "earwig").error.is_some());
        // A broken block is reported and left alone.
        fs::write(&zshrc, format!("x\n{BEGIN}\ny\n")).unwrap();
        assert!(install(Shell::Zsh, &zshrc, "earwig").is_err());
        assert!(remove(Shell::Zsh, &zshrc).is_err());
        assert_eq!(
            fs::read_to_string(&zshrc).unwrap(),
            format!("x\n{BEGIN}\ny\n")
        );
    }
}
