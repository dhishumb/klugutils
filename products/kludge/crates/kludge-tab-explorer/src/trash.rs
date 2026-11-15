//! Move files to the OS trash instead of deleting them (`dd` / `D` with
//! `[files] trash = true`).
//!
//! Two layouts, both reachable on any OS so both are tested everywhere:
//!
//! - **macOS**: `~/.Trash/<name>` (a unique name when taken). The
//!   `trash` command, when on `PATH`, is preferred in production - it
//!   records "put back" - and the plain move is the fallback.
//! - **XDG** (Linux and the rest): `$XDG_DATA_HOME/Trash` (default
//!   `~/.local/share/Trash`), the file under `files/<name>` and a
//!   `info/<name>.trashinfo` beside it (`Path=` percent-encoded,
//!   `DeletionDate=`), per the freedesktop.org trash spec.
//!
//! A move across filesystems falls back to copy + remove.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Which trash layout to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrashKind {
    /// `~/.Trash`.
    MacOs,
    /// The freedesktop.org trash (`files/` + `info/`).
    Xdg,
}

impl TrashKind {
    /// This platform's layout.
    pub fn native() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Xdg
        }
    }
}

/// Where the trash lives and how to reach it.
#[derive(Clone, Debug)]
pub struct Trash {
    pub kind: TrashKind,
    /// `$HOME`.
    pub home: PathBuf,
    /// `$XDG_DATA_HOME`, when set (XDG only).
    pub data_home: Option<PathBuf>,
    /// Use the `trash` command when it is on `PATH` (macOS, production).
    pub use_command: bool,
}

impl Trash {
    /// The trash of the user running kludge (the server's `$HOME`, which
    /// is the user's own: the daemon runs as them).
    pub fn native() -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        Some(Self {
            kind: TrashKind::native(),
            home,
            data_home: std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute()),
            use_command: true,
        })
    }

    /// The directory files land in.
    pub fn files_dir(&self) -> PathBuf {
        match self.kind {
            TrashKind::MacOs => self.home.join(".Trash"),
            TrashKind::Xdg => self.xdg_root().join("files"),
        }
    }

    fn xdg_root(&self) -> PathBuf {
        self.data_home
            .clone()
            .unwrap_or_else(|| self.home.join(".local").join("share"))
            .join("Trash")
    }

    /// Move `path` into the trash. Returns where it went.
    pub fn put(&self, path: &Path) -> io::Result<PathBuf> {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()?.join(path)
        };
        if fs::symlink_metadata(&abs).is_err() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such file"));
        }
        match self.kind {
            TrashKind::MacOs => {
                if self.use_command
                    && crate::has_program("trash")
                    && std::process::Command::new("trash")
                        .arg(&abs)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .status()
                        .is_ok_and(|s| s.success())
                {
                    return Ok(self.files_dir());
                }
                let dir = self.files_dir();
                fs::create_dir_all(&dir)?;
                let dst = unique_in(&dir, file_name(&abs)?);
                crate::move_path(&abs, &dst)?;
                Ok(dst)
            }
            TrashKind::Xdg => {
                let root = self.xdg_root();
                let files = root.join("files");
                let info = root.join("info");
                fs::create_dir_all(&files)?;
                fs::create_dir_all(&info)?;
                // Reserve the name with the info file first (the spec's
                // order: `create_new` makes the reservation atomic).
                let base = file_name(&abs)?;
                let mut n = 0u32;
                let (name, mut info_file) = loop {
                    let name = if n == 0 {
                        base.to_string()
                    } else {
                        numbered(base, n)
                    };
                    n += 1;
                    if files.join(&name).exists() {
                        continue;
                    }
                    match fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(info.join(format!("{name}.trashinfo")))
                    {
                        Ok(f) => break (name, f),
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                        Err(e) => return Err(e),
                    }
                };
                use std::io::Write;
                write!(
                    info_file,
                    "[Trash Info]\nPath={}\nDeletionDate={}\n",
                    percent_encode(&abs),
                    deletion_date(SystemTime::now())
                )?;
                let dst = files.join(&name);
                if let Err(e) = crate::move_path(&abs, &dst) {
                    let _ = fs::remove_file(info.join(format!("{name}.trashinfo")));
                    return Err(e);
                }
                Ok(dst)
            }
        }
    }
}

fn file_name(p: &Path) -> io::Result<&str> {
    p.file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))
}

/// `name 2.ext` style, as Finder does.
fn numbered(base: &str, n: u32) -> String {
    match base.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} {n}.{ext}"),
        _ => format!("{base} {n}"),
    }
}

fn unique_in(dir: &Path, base: &str) -> PathBuf {
    let first = dir.join(base);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    (1..u32::MAX)
        .map(|n| dir.join(numbered(base, n)))
        .find(|p| fs::symlink_metadata(p).is_err())
        .unwrap_or(first)
}

/// The spec's `Path=`: the absolute path, bytes outside the unreserved
/// set and `/` percent-encoded.
fn percent_encode(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `YYYY-MM-DDThh:mm:ss` (UTC; the spec asks for local time, which needs
/// a time-zone database kludge does not carry - a restore still works).
fn deletion_date(t: SystemTime) -> String {
    let secs = t
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to (year, month, day) - Howard Hinnant's
/// algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kludge-trash-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// macOS layout under a temp HOME: `~/.Trash/<name>`, a second file
    /// of the same name gets `name 1.ext`, a directory moves whole.
    #[test]
    fn macos_layout_moves_into_dot_trash_with_unique_names() {
        let home = tmp("mac");
        let work = home.join("work");
        fs::create_dir_all(work.join("dir/sub")).unwrap();
        fs::write(work.join("a.txt"), "1").unwrap();
        fs::write(work.join("dir/sub/x"), "x").unwrap();
        let t = Trash {
            kind: TrashKind::MacOs,
            home: home.clone(),
            data_home: None,
            use_command: false,
        };
        assert_eq!(
            t.put(&work.join("a.txt")).unwrap(),
            home.join(".Trash/a.txt")
        );
        fs::write(work.join("a.txt"), "2").unwrap();
        assert_eq!(
            t.put(&work.join("a.txt")).unwrap(),
            home.join(".Trash/a 1.txt")
        );
        assert_eq!(
            fs::read_to_string(home.join(".Trash/a 1.txt")).unwrap(),
            "2"
        );
        t.put(&work.join("dir")).unwrap();
        assert!(home.join(".Trash/dir/sub/x").is_file());
        assert!(!work.join("a.txt").exists() && !work.join("dir").exists());
        assert!(t.put(&work.join("gone")).is_err());
        let _ = fs::remove_dir_all(&home);
    }

    /// XDG layout under a temp HOME: `files/<name>` plus
    /// `info/<name>.trashinfo` with the encoded path and a date; a clash
    /// is numbered; `$XDG_DATA_HOME` wins when given.
    #[test]
    fn xdg_layout_writes_files_and_info() {
        let home = tmp("xdg");
        let work = home.join("my work");
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("b.rs"), "fn x() {}").unwrap();
        let t = Trash {
            kind: TrashKind::Xdg,
            home: home.clone(),
            data_home: None,
            use_command: false,
        };
        let root = home.join(".local/share/Trash");
        assert_eq!(t.put(&work.join("b.rs")).unwrap(), root.join("files/b.rs"));
        let info = fs::read_to_string(root.join("info/b.rs.trashinfo")).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath="), "{info}");
        assert!(info.contains("my%20work/b.rs"), "{info}");
        let date = info
            .lines()
            .find_map(|l| l.strip_prefix("DeletionDate="))
            .unwrap();
        assert_eq!(date.len(), 19, "{date}");
        assert_eq!(&date[10..11], "T");
        fs::write(work.join("b.rs"), "again").unwrap();
        assert_eq!(
            t.put(&work.join("b.rs")).unwrap(),
            root.join("files/b 1.rs")
        );
        assert!(root.join("info/b 1.rs.trashinfo").is_file());

        let data = home.join("data");
        let t2 = Trash {
            data_home: Some(data.clone()),
            ..t
        };
        fs::write(work.join("c"), "c").unwrap();
        assert_eq!(t2.put(&work.join("c")).unwrap(), data.join("Trash/files/c"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }
}
