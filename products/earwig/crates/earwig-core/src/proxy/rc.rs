//! Installing the shell integration: one marked block in the shell's rc
//! file (`${ZDOTDIR:-$HOME}/.zshrc`, `~/.bashrc`) that loads the code of
//! `earwig shell-init <shell> --default-on` ([`super::shell`]) in every
//! new interactive shell. No sudo; `earwig install --shell-only` and the
//! window's "Install shell integration" do this, `earwig uninstall
//! --shell-only` and "Remove" undo it.
//!
//! **A shell start runs no process.** Installing writes that code once to
//! a file in earwig's state directory ([`init_path`]:
//! `shell-init.zsh`, `shell-init.bash`, mode 0600), and the block only
//! sources it, with builtins: earwig is there (`command -v` / `[ -x ]`),
//! the file is a readable regular file (`[ -f ] && [ -r ]`: never a FIFO
//! that would block), and its first line, read with `read`, starts with
//! [`INIT_HEADER`]. A missing, empty or foreign file is not sourced and
//! nothing is shown. A hung or broken `earwig` binary cannot hold up a
//! new shell, because the shell never starts it. (0.2.0's block ran
//! `earwig shell-init` at every shell start; installing again replaces it
//! in place.)
//!
//! The block is delimited by [`BEGIN`] and [`END`] comment lines and
//! starts with an empty line:
//!
//! ```text
//!
//! # >>> earwig shell integration >>>
//! # Follows earwig's "HTTPS proxy for my shells" toggle at each prompt ...
//! if command -v earwig >/dev/null 2>&1 && [ -f '/Users/me/.klugutils/data/earwig/shell-init.zsh' ] && [ -r '/Users/me/.klugutils/data/earwig/shell-init.zsh' ]; then IFS= read -r _earwig_l < '/Users/me/.klugutils/data/earwig/shell-init.zsh'; case "$_earwig_l" in '# earwig shell integration'*) . '/Users/me/.klugutils/data/earwig/shell-init.zsh' ;; esac; unset _earwig_l; fi
//! # <<< earwig shell integration <<<
//! ```
//!
//! - **Idempotent**: installing again replaces the block in place (and
//!   changes nothing when it is the same, and the file holds what this
//!   earwig would write); there is never a second one.
//! - **Exact removal**: removing takes out the block and the newline that
//!   was added before it, so a file installed into and then removed from is
//!   byte-identical to what it was. Nothing outside the markers is touched.
//!   The code file goes too.
//! - **Safe writes**: the new text goes to a temporary file next to the
//!   rc file, gets the rc file's permissions and is renamed over it. A
//!   symlinked rc file (dotfile managers) is resolved and its target is
//!   edited; the link stays a link. A dangling link, or a begin marker
//!   without an end marker, is an error and nothing is written.
//!
//! The functions take explicit paths ([`RcEnv`], and the state directory
//! the code file goes in) so tests and installers can point them at a
//! temporary HOME.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::shell::{Shell, ShellInitOptions, shell_init};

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

/// The code file the block for `shell` sources, in earwig's state
/// directory `dir` ([`super::shared::state_dir`]).
pub fn init_path(dir: &Path, shell: Shell) -> PathBuf {
    dir.join(format!("shell-init.{}", shell.name()))
}

/// What that file holds: `earwig shell-init <shell> --default-on`'s code,
/// reading the shared proxy's state in `dir`.
pub fn init_code(shell: Shell, earwig: &str, dir: &Path) -> String {
    shell_init(
        shell,
        &ShellInitOptions {
            default_on: true,
            state_dir: Some(dir.to_path_buf()),
            earwig: Some(earwig.to_string()),
        },
    )
}

/// The block naming earwig as `earwig` (a command on `$PATH`, checked
/// with `command -v`) or an absolute path (checked with `[ -x ]`), and
/// sourcing the code file `init` ([`init_path`], which says the shell).
/// Starts with `\n` and ends with `\n`. It starts no process: every test
/// in it is a builtin. A shell never breaks or waits on earwig's account:
/// when earwig is missing, or the file is missing, not a regular readable
/// file, or does not start with [`INIT_HEADER`] (garbage, a replaced
/// file), nothing is sourced and nothing is shown.
pub fn block(earwig: &str, init: &Path) -> String {
    let f = quote(&init.to_string_lossy());
    let have = if earwig == "earwig" || earwig.is_empty() {
        "command -v earwig >/dev/null 2>&1".to_string()
    } else {
        format!("[ -x {} ]", quote(earwig))
    };
    let line = format!(
        "if {have} && [ -f {f} ] && [ -r {f} ]; then IFS= read -r _earwig_l < {f}; case \"$_earwig_l\" in '{INIT_HEADER}'*) . {f} ;; esac; unset _earwig_l; fi"
    );
    format!(
        "\n{BEGIN}\n\
         # Follows earwig's \"HTTPS proxy for my shells\" toggle (the window, or\n\
         # `earwig proxy on|off`) at each prompt. Added by `earwig install`;\n\
         # `earwig uninstall --shell-only` removes this block. Starts no process.\n\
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
    /// path, same version of the block), and so is the code file it
    /// sources ([`RcStatus::init_file`]).
    pub current: bool,
    /// The code file the block sources (in earwig's state directory).
    pub init_file: PathBuf,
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

/// Whether the code file for `shell` holds exactly what installing now
/// would write there.
fn init_current(shell: Shell, earwig: &str, dir: &Path) -> bool {
    let p = init_path(dir, shell);
    let regular = fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_file());
    regular && fs::read_to_string(&p).is_ok_and(|t| t == init_code(shell, earwig, dir))
}

/// The state of `shell`'s rc file at `path`, compared with the block for
/// `earwig` and the code file in the state directory `dir`.
pub fn rc_status(shell: Shell, path: &Path, earwig: &str, dir: &Path) -> RcStatus {
    let init = init_path(dir, shell);
    let mut st = RcStatus {
        shell: shell.name(),
        path: path.to_path_buf(),
        target: None,
        exists: false,
        installed: false,
        current: false,
        init_file: init.clone(),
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
                st.current = b == block(earwig, &init) && init_current(shell, earwig, dir);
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
pub fn plan_install(
    shell: Shell,
    path: &Path,
    earwig: &str,
    dir: &Path,
) -> std::io::Result<(PathBuf, String)> {
    let target = resolve(path).map_err(io_err)?;
    let text = match &target {
        Some(t) => fs::read_to_string(t)?,
        None => String::new(),
    };
    let new = with_block(&text, &block(earwig, &init_path(dir, shell))).map_err(io_err)?;
    Ok((target.unwrap_or_else(|| path.to_path_buf()), new))
}

/// Write the code file for `shell` in `dir` (made 0700 if missing) when it
/// does not already hold [`init_code`]; whether it was written.
fn write_init(shell: Shell, earwig: &str, dir: &Path) -> std::io::Result<bool> {
    if init_current(shell, earwig, dir) {
        return Ok(false);
    }
    super::shared::ensure_state_dir(dir)?;
    write_atomic(
        &init_path(dir, shell),
        &init_code(shell, earwig, dir),
        0o600,
    )?;
    Ok(true)
}

/// Add (or update) the block in `shell`'s rc file at `path`, and write the
/// code file it sources in the state directory `dir` first (so a block
/// never names a file that is not there). Creates the rc file (mode 0644)
/// when it does not exist. An rc file whose block is already current is
/// not rewritten.
pub fn install(shell: Shell, path: &Path, earwig: &str, dir: &Path) -> std::io::Result<RcResult> {
    let target = resolve(path).map_err(io_err)?;
    let (text, mode) = match &target {
        Some(t) => (
            fs::read_to_string(t)?,
            fs::metadata(t)?.permissions().mode() & 0o7777,
        ),
        None => (String::new(), 0o644),
    };
    let had = find_block(&text).map_err(io_err)?.is_some();
    let new = with_block(&text, &block(earwig, &init_path(dir, shell))).map_err(io_err)?;
    let target = target.unwrap_or_else(|| path.to_path_buf());
    let wrote_init = write_init(shell, earwig, dir)?;
    let change = if new == text {
        if wrote_init {
            RcChange::Updated
        } else {
            RcChange::Unchanged
        }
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

/// Remove the code file for `shell` from `dir`: only a regular file (or a
/// link) of that name; a missing one is fine.
fn remove_init(shell: Shell, dir: &Path) -> std::io::Result<()> {
    let p = init_path(dir, shell);
    match fs::symlink_metadata(&p) {
        Ok(m) if !m.is_dir() => fs::remove_file(&p),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Take the block out of `shell`'s rc file at `path`, leaving every other
/// byte as it was, then the code file it sourced from `dir`. A missing rc
/// file, or one without the block, is left alone (`NotPresent`).
pub fn remove(shell: Shell, path: &Path, dir: &Path) -> std::io::Result<RcResult> {
    let not_present = |target: PathBuf| RcResult {
        shell: shell.name(),
        path: path.to_path_buf(),
        target,
        change: RcChange::NotPresent,
    };
    let Some(target) = resolve(path).map_err(io_err)? else {
        remove_init(shell, dir)?;
        return Ok(not_present(path.to_path_buf()));
    };
    let text = fs::read_to_string(&target)?;
    if find_block(&text).map_err(io_err)?.is_none() {
        remove_init(shell, dir)?;
        return Ok(not_present(target));
    }
    let new = without_block(&text).map_err(io_err)?;
    let mode = fs::metadata(&target)?.permissions().mode() & 0o7777;
    write_atomic(&target, &new, mode)?;
    remove_init(shell, dir)?;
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
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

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

    /// 0.2.0's block for zsh and `earwig` on PATH, exactly as it wrote it:
    /// it ran `earwig shell-init` at every shell start.
    const BLOCK_0_2_0: &str = "\n# >>> earwig shell integration >>>\n\
        # Follows earwig's \"HTTPS proxy for my shells\" toggle (the window, or\n\
        # `earwig proxy on|off`) at each prompt. Added by `earwig install`;\n\
        # `earwig uninstall --shell-only` removes this block.\n\
        if command -v earwig >/dev/null 2>&1; then _earwig_init=\"$(earwig shell-init zsh --default-on 2>/dev/null)\" && case \"$_earwig_init\" in '# earwig shell integration'*) eval \"$_earwig_init\" ;; esac; unset _earwig_init; fi\n\
        # <<< earwig shell integration <<<\n";

    #[test]
    fn the_block_round_trips_byte_for_byte() {
        let init = Path::new("/Users/me/.klugutils/data/earwig/shell-init.zsh");
        let b = block("earwig", init);
        assert!(b.starts_with("\n# >>> earwig shell integration >>>\n"));
        assert!(b.ends_with("# <<< earwig shell integration <<<\n"));
        assert!(
            b.contains(
                "if command -v earwig >/dev/null 2>&1 && [ -f '/Users/me/.klugutils/data/earwig/shell-init.zsh' ] && [ -r '/Users/me/.klugutils/data/earwig/shell-init.zsh' ]; then IFS= read -r _earwig_l < '/Users/me/.klugutils/data/earwig/shell-init.zsh'; case \"$_earwig_l\" in '# earwig shell integration'*) . '/Users/me/.klugutils/data/earwig/shell-init.zsh' ;; esac; unset _earwig_l; fi"
            ),
            "{b}"
        );
        // Its code starts no process: no command substitution, no earwig
        // subcommand, no eval.
        let code: Vec<&str> = b.lines().filter(|l| !l.starts_with('#')).collect();
        for bad in ["$(", "`", "shell-init zsh", "eval"] {
            assert!(code.iter().all(|l| !l.contains(bad)), "{bad}: {b}");
        }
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
            let b2 = block("/opt/earwig/bin/earwig", init);
            let updated = with_block(&with, &b2).unwrap();
            assert_eq!(updated.matches(BEGIN).count(), 1);
            assert_eq!(without_block(&updated).unwrap(), original);
        }
        // Text after the block (the user added lines later) stays.
        let with = format!("{}alias x=y\n", with_block("a\n", &b).unwrap());
        assert_eq!(without_block(&with).unwrap(), "a\nalias x=y\n");
        // Paths are quoted; earwig by path is checked with -x.
        let p = block(
            "/Users/me/my tools/earwig",
            Path::new("/Users/me/it's here/shell-init.bash"),
        );
        assert!(
            p.contains(
                "if [ -x '/Users/me/my tools/earwig' ] && [ -f '/Users/me/it'\\''s here/shell-init.bash' ]"
            ),
            "{p}"
        );
        // What the block sources is what `shell-init --default-on` prints.
        for sh in [Shell::Zsh, Shell::Bash] {
            let code = init_code(sh, "earwig", Path::new("/tmp/x"));
            assert!(code.starts_with(INIT_HEADER), "{sh:?}");
            assert!(code.contains("--default-on, as installed"), "{sh:?}");
        }
        assert_eq!(
            init_path(Path::new("/d"), Shell::Bash),
            Path::new("/d/shell-init.bash")
        );
    }

    #[test]
    fn a_0_2_0_block_is_replaced_in_place_and_removal_is_exact() {
        let t = Tmp::new("old");
        let dir = t.0.join("state");
        let zshrc = t.0.join(".zshrc");
        let before = "# mine\nexport A=1\n";
        let after = "alias ll='ls -l'\n";
        fs::write(&zshrc, format!("{before}{BLOCK_0_2_0}{after}")).unwrap();
        // 0.2.0's block is found, and is not current.
        let st = rc_status(Shell::Zsh, &zshrc, "earwig", &dir);
        assert!(st.installed && !st.current && st.error.is_none());
        let r = install(Shell::Zsh, &zshrc, "earwig", &dir).unwrap();
        assert_eq!(r.change, RcChange::Updated);
        let text = fs::read_to_string(&zshrc).unwrap();
        let new = block("earwig", &init_path(&dir, Shell::Zsh));
        // In place: the same lines before and after, one block.
        assert_eq!(text, format!("{before}{new}{after}"));
        assert!(!text.contains("_earwig_init"));
        assert!(rc_status(Shell::Zsh, &zshrc, "earwig", &dir).current);
        // Removed: the file as it was before any block, byte for byte.
        assert_eq!(
            remove(Shell::Zsh, &zshrc, &dir).unwrap().change,
            RcChange::Removed
        );
        assert_eq!(
            fs::read_to_string(&zshrc).unwrap(),
            format!("{before}{after}")
        );
        assert!(!init_path(&dir, Shell::Zsh).exists());
    }

    #[test]
    fn broken_markers_are_errors_not_guesses() {
        assert!(find_block(&format!("a\n{BEGIN}\nb\n")).is_err());
        assert!(find_block(&format!("a\n{END}\nb\n")).is_err());
        let b = block("earwig", Path::new("/x/shell-init.zsh"));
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
        let dir = t.0.join("state");
        assert_eq!(env.rc_path(Shell::Zsh), t.0.join("zdot/.zshrc"));
        assert_eq!(env.rc_path(Shell::Bash), t.0.join("home/.bashrc"));
        assert_eq!(env.default_shells(), vec![Shell::Zsh]);

        // A missing file is created with the block; removing leaves it empty.
        let zshrc = env.rc_path(Shell::Zsh);
        let st = rc_status(Shell::Zsh, &zshrc, "earwig", &dir);
        assert!(!st.exists && !st.installed && st.error.is_none());
        let r = install(Shell::Zsh, &zshrc, "earwig", &dir).unwrap();
        assert_eq!(r.change, RcChange::Added);
        assert_eq!(
            fs::metadata(&zshrc).unwrap().permissions().mode() & 0o777,
            0o644
        );
        // The code file: private, in a private folder, what shell-init prints.
        let init = init_path(&dir, Shell::Zsh);
        assert_eq!(
            fs::read_to_string(&init).unwrap(),
            init_code(Shell::Zsh, "earwig", &dir)
        );
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&init), mode(&dir)), (0o600, 0o700));
        let st = rc_status(Shell::Zsh, &zshrc, "earwig", &dir);
        assert!(st.installed && st.current);
        assert_eq!(st.init_file, init);
        assert!(!rc_status(Shell::Zsh, &zshrc, "/other/earwig", &dir).current);
        let ino = fs::metadata(&zshrc).unwrap().ino();
        assert_eq!(
            install(Shell::Zsh, &zshrc, "earwig", &dir).unwrap().change,
            RcChange::Unchanged
        );
        // Current: the rc file is not rewritten (the same inode).
        assert_eq!(fs::metadata(&zshrc).unwrap().ino(), ino);
        // A code file changed (another earwig wrote it) or gone is not
        // current; installing puts it back without touching the rc file.
        fs::write(&init, "# earwig shell integration (older)\n").unwrap();
        assert!(!rc_status(Shell::Zsh, &zshrc, "earwig", &dir).current);
        assert_eq!(
            install(Shell::Zsh, &zshrc, "earwig", &dir).unwrap().change,
            RcChange::Updated
        );
        assert_eq!(fs::metadata(&zshrc).unwrap().ino(), ino);
        fs::remove_file(&init).unwrap();
        assert!(!rc_status(Shell::Zsh, &zshrc, "earwig", &dir).current);
        install(Shell::Zsh, &zshrc, "earwig", &dir).unwrap();
        assert!(rc_status(Shell::Zsh, &zshrc, "earwig", &dir).current);
        assert_eq!(fs::metadata(&zshrc).unwrap().ino(), ino);
        assert_eq!(
            remove(Shell::Zsh, &zshrc, &dir).unwrap().change,
            RcChange::Removed
        );
        assert_eq!(fs::read_to_string(&zshrc).unwrap(), "");
        assert!(!init.exists());
        assert_eq!(
            remove(Shell::Zsh, &zshrc, &dir).unwrap().change,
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
        let (would, text) = plan_install(Shell::Bash, &link, "earwig", &dir).unwrap();
        assert_eq!(would, real.canonicalize().unwrap());
        assert_eq!(fs::read_to_string(&real).unwrap(), original, "dry run");
        assert!(!init_path(&dir, Shell::Bash).exists(), "dry run");
        let r = install(Shell::Bash, &link, "earwig", &dir).unwrap();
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
        remove(Shell::Bash, &link, &dir).unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), original);
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(!init_path(&dir, Shell::Bash).exists());

        // A dangling symlink is an error and nothing is created.
        let dangling = t.0.join("home/.dangling");
        std::os::unix::fs::symlink(t.0.join("nowhere"), &dangling).unwrap();
        assert!(install(Shell::Zsh, &dangling, "earwig", &dir).is_err());
        assert!(!t.0.join("nowhere").exists());
        assert!(
            rc_status(Shell::Zsh, &dangling, "earwig", &dir)
                .error
                .is_some()
        );
        // A broken block is reported and left alone.
        fs::write(&zshrc, format!("x\n{BEGIN}\ny\n")).unwrap();
        assert!(install(Shell::Zsh, &zshrc, "earwig", &dir).is_err());
        assert!(remove(Shell::Zsh, &zshrc, &dir).is_err());
        assert_eq!(
            fs::read_to_string(&zshrc).unwrap(),
            format!("x\n{BEGIN}\ny\n")
        );
    }

    /// `script` in `shell` (no rc file of the system's or the user's), in
    /// its own process group, which is killed with all it started once it
    /// returns or after `limit`: (returned in time, stdout, stderr).
    fn run_bounded(
        shell: Shell,
        home: &Path,
        script: &str,
        limit: Duration,
    ) -> (bool, String, String) {
        let mut cmd = match shell {
            Shell::Zsh => {
                let mut c = Command::new("/bin/zsh");
                c.args(["-f", "-c", script]);
                c
            }
            Shell::Bash => {
                let mut c = Command::new("/bin/bash");
                c.args(["--norc", "--noprofile", "-c", script]);
                c
            }
        };
        let out_path = home.join("out");
        let err_path = home.join("err");
        cmd.env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(fs::File::create(&out_path).unwrap())
            .stderr(fs::File::create(&err_path).unwrap())
            .process_group(0);
        let mut child = cmd.spawn().unwrap();
        let start = Instant::now();
        let done = loop {
            if child.try_wait().unwrap().is_some() {
                break true;
            }
            if start.elapsed() > limit {
                break false;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        // SAFETY: the process group this test started (process_group(0)).
        unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
        let _ = child.wait();
        (
            done,
            fs::read_to_string(&out_path).unwrap_or_default(),
            fs::read_to_string(&err_path).unwrap_or_default(),
        )
    }

    #[test]
    fn a_shell_start_runs_no_process_and_sources_only_earwigs_code() {
        let t = Tmp::new("start");
        let home = t.0.join("home");
        let dir = t.0.join("state");
        fs::create_dir_all(&home).unwrap();
        // A stand-in earwig that never answers, and leaves a mark when run.
        let ran = t.0.join("ran");
        let standin = t.0.join("bin/earwig");
        fs::create_dir_all(standin.parent().unwrap()).unwrap();
        fs::write(
            &standin,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\nexec sleep 60\n",
                ran.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&standin, fs::Permissions::from_mode(0o755)).unwrap();
        let earwig = standin.to_str().unwrap();
        let probe =
            "if typeset -f _earwig_precmd >/dev/null 2>&1; then echo LOADED; else echo NONE; fi";
        let mut shells = vec![Shell::Zsh];
        if Path::new("/bin/bash").exists() {
            shells.push(Shell::Bash);
        }
        for sh in shells {
            let rc = home.join(format!("rc.{}", sh.name()));
            let init = init_path(&dir, sh);
            let _ = fs::remove_file(&init);
            fs::write(&rc, block(earwig, &init)).unwrap();
            let script = format!(". '{}'\n{probe}\n", rc.display());
            let run = |what: &str| {
                let start = Instant::now();
                let (done, out, err) = run_bounded(sh, &home, &script, Duration::from_secs(10));
                assert!(done, "{sh:?} {what}: the shell did not return");
                assert!(start.elapsed() < Duration::from_secs(5), "{sh:?} {what}");
                assert!(!ran.exists(), "{sh:?} {what}: earwig was started");
                assert_eq!(err, "", "{sh:?} {what}: nothing is shown");
                out
            };
            // No code file: nothing.
            assert_eq!(run("missing"), "NONE\n");
            // Empty, garbage, the header not on the first line: nothing.
            fs::create_dir_all(&dir).unwrap();
            for bad in [
                "",
                "echo PWNED\n",
                "echo PWNED",
                "\n# earwig shell integration\necho PWNED\n",
                "#!/bin/sh earwig shell integration\necho PWNED\n",
            ] {
                fs::write(&init, bad).unwrap();
                assert_eq!(run(&format!("garbage {bad:?}")), "NONE\n");
            }
            // A FIFO would block a read: it is never opened.
            fs::remove_file(&init).unwrap();
            let c = std::ffi::CString::new(init.to_str().unwrap()).unwrap();
            // SAFETY: mkfifo on a path in this test's folder.
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
            assert_eq!(run("fifo"), "NONE\n");
            fs::remove_file(&init).unwrap();
            // The real code: loaded, and still no earwig started.
            install(sh, &rc, earwig, &dir).unwrap();
            assert_eq!(run("installed"), "LOADED\n");
            // earwig gone (removed by hand): nothing, though the file is there.
            fs::rename(&standin, t.0.join("bin/gone")).unwrap();
            assert_eq!(run("no earwig"), "NONE\n");
            fs::rename(t.0.join("bin/gone"), &standin).unwrap();
        }

        // The stand-in does hold up a shell that runs it: with it on PATH,
        // 0.2.0's block starts it and does not return.
        let rc = home.join("rc.old");
        fs::write(&rc, BLOCK_0_2_0).unwrap();
        let script = format!(
            "PATH='{}':$PATH\n. '{}'\n{probe}\n",
            standin.parent().unwrap().display(),
            rc.display()
        );
        let (done, _, _) = run_bounded(Shell::Zsh, &home, &script, Duration::from_secs(2));
        assert!(!done, "0.2.0's block waits on earwig");
        assert!(ran.exists(), "0.2.0's block starts earwig");
    }
}
