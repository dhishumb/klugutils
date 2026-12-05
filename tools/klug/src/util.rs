//! Small helpers: paths, hashes, versions, time, child processes.

use std::cmp::Ordering;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

/// klug's errors are messages for the user.
pub type Result<T> = std::result::Result<T, String>;

/// `~/x` against `home`; anything else as given.
pub fn expand(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        home.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(path)
    }
}

/// `path` with `home` shown as `~`, for output.
pub fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Whether this process may write in `dir` (access(2): nothing is written).
pub fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid NUL-terminated path for the call.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// The sha256 of a file's bytes, in hex. Only binaries and config files are
/// hashed; stores are never read.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The first `x.y.z` token in a `--version` output (`v` and a trailing
/// `-pre` or `+build` allowed). `kludge --version` prints a banner first and
/// `tatami --version` a build hash after, so position can't be relied on.
pub fn parse_version(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|tok| {
        let tok = tok.trim_matches(|c: char| c == ',' || c == '(' || c == ')');
        let tok = tok.strip_prefix('v').unwrap_or(tok);
        let core = tok.split(['-', '+']).next().unwrap_or("");
        let parts: Vec<&str> = core.split('.').collect();
        let ok = parts.len() == 3
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
        ok.then(|| tok.to_string())
    })
}

/// A tag's version: `v3.5.1` is `3.5.1`.
pub fn tag_version(tag: &str) -> &str {
    tag.strip_prefix('v').unwrap_or(tag)
}

fn numbers(v: &str) -> Vec<u64> {
    tag_version(v)
        .split(['-', '+'])
        .next()
        .unwrap_or("")
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

/// Compares two versions by their numeric parts.
pub fn cmp_versions(a: &str, b: &str) -> Ordering {
    numbers(a).cmp(&numbers(b))
}

/// Whether `version` meets a requirement such as `>=8.3.1`.
pub fn satisfies(version: &str, req: &str) -> Result<bool> {
    let req = req.trim();
    let (op, want) = ["<=", ">=", "=", "<", ">"]
        .iter()
        .find_map(|op| req.strip_prefix(op).map(|rest| (*op, rest.trim())))
        .unwrap_or(("=", req));
    if parse_version(want).is_none() {
        return Err(format!("bad requirement {req:?} (want e.g. >=1.2.3)"));
    }
    let o = cmp_versions(version, want);
    Ok(match op {
        ">=" => o != Ordering::Less,
        ">" => o == Ordering::Greater,
        "<=" => o != Ordering::Greater,
        "<" => o == Ordering::Less,
        _ => o == Ordering::Equal,
    })
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// `2026-11-14` to its day number since 1970-01-01 (the inverse of
/// `civil`); None for anything else.
pub fn day_of(date: &str) -> Option<i64> {
    let b = date.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = date[..4].parse().ok()?;
    let m: i64 = date[5..7].parse().ok()?;
    let d: i64 = date[8..].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    // `2026-02-31` is not a date: it must read back as itself.
    (self::date(days * 86_400) == date).then_some(days)
}

/// `date` moved by `days` (`2026-11-23` + 7 is `2026-11-30`).
pub fn add_days(date: &str, days: i64) -> Option<String> {
    day_of(date).map(|d| self::date((d + days) * 86_400))
}

/// `2026-11-14` (UTC).
pub fn date(secs: i64) -> String {
    let (y, m, d) = civil(secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// `2026-11-14 19:20:05Z`.
pub fn timestamp(secs: i64) -> String {
    let rem = secs.rem_euclid(86_400);
    format!(
        "{} {:02}:{:02}:{:02}Z",
        date(secs),
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// `2026-11-25T04:09:42` (UTC): how tracing's log lines start.
pub fn iso_utc(secs: i64) -> String {
    let rem = secs.rem_euclid(86_400);
    format!(
        "{}T{:02}:{:02}:{:02}",
        date(secs),
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// `2026-11-24 23:09:42` (local time, else UTC): how Pluck's log lines
/// start.
pub fn local_stamp(secs: i64) -> String {
    let t: libc::time_t = secs as libc::time_t;
    // SAFETY: localtime_r fills the zeroed struct from a valid time_t.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return iso_utc(secs).replace('T', " ");
        }
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

/// The local date of `secs` (`2026-11-10`), else the UTC one.
pub fn local_day(secs: i64) -> String {
    let t: libc::time_t = secs as libc::time_t;
    // SAFETY: localtime_r fills the zeroed struct from a valid time_t.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return date(secs);
        }
        format!(
            "{:04}-{:02}-{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday
        )
    }
}

/// Today's local date (`date +%Y-%m-%d`), else the UTC one.
pub fn local_date() -> String {
    Command::new("date")
        .arg("+%Y-%m-%d")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|d| d.len() == 10)
        .unwrap_or_else(|| date(now_secs()))
}

/// `hostname -s`; else (Arch has no hostname(1) by default) the kernel's
/// name up to its first dot; else `unknown`.
pub fn hostname() -> String {
    Command::new("hostname")
        .arg("-s")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|h| !h.is_empty())
        .or_else(|| {
            std::fs::read_to_string("/proc/sys/kernel/hostname")
                .ok()
                .map(|h| h.trim().split('.').next().unwrap_or("").to_string())
                .filter(|h| !h.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

/// Runs `cmd` with its output captured; kills it after `limit`. Returns
/// (exit success, stdout + stderr).
pub fn capture(mut cmd: Command, limit: Duration) -> Result<(bool, String)> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_end(&mut s);
        }
        s
    });
    let ereader = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_end(&mut s);
        }
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(st) => break st,
            None if start.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("timed out after {}s", limit.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let mut text = String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned();
    text.push_str(&String::from_utf8_lossy(
        &ereader.join().unwrap_or_default(),
    ));
    Ok((status.success(), text))
}

/// Creates `dir` (and parents) with mode 700 on the last component.
pub fn private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    set_mode(dir, 0o700)
}

pub fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| format!("chmod {}: {e}", path.display()))
}

/// Writes `data` to a new or truncated file with mode 600.
pub fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("create {}: {e}", path.display()))?;
    f.write_all(data)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    set_mode(path, 0o600)
}

/// Every path under `root` (itself first, parents before children) that a
/// backup keeps: folders, regular files and symlinks (not followed).
/// Sockets, pipes and devices are left out, and so is anything at or under
/// a path in `exclude`. Only metadata is read.
pub fn walk(root: &Path, exclude: &[PathBuf]) -> Result<Vec<(PathBuf, u64)>> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(p) = stack.pop() {
        if exclude.iter().any(|x| p.starts_with(x)) {
            continue;
        }
        let md = p
            .symlink_metadata()
            .map_err(|e| format!("{}: {e}", p.display()))?;
        let ft = md.file_type();
        if ft.is_dir() {
            found.push((p.clone(), 0));
            let mut kids: Vec<PathBuf> = std::fs::read_dir(&p)
                .map_err(|e| format!("{}: {e}", p.display()))?
                .flatten()
                .map(|e| e.path())
                .collect();
            kids.sort();
            stack.extend(kids.into_iter().rev());
        } else if ft.is_file() {
            found.push((p, md.len()));
        } else if ft.is_symlink() {
            found.push((p, 0));
        }
    }
    Ok(found)
}

/// The bytes in regular files under `root` (0 when it is missing).
pub fn dir_size(root: &Path, exclude: &[PathBuf]) -> u64 {
    walk(root, exclude)
        .map(|v| v.iter().map(|(_, n)| n).sum())
        .unwrap_or(0)
}

/// `1.2 GB`, `340 KB`, `12 B`.
pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// Free bytes on the file system holding `path` (its nearest existing
/// ancestor), from `df -Pk`.
pub fn free_bytes(path: &Path) -> Result<u64> {
    let mut at = path.to_path_buf();
    while !at.exists() {
        if !at.pop() {
            return Err(format!("no existing folder above {}", path.display()));
        }
    }
    let out = Command::new("df")
        .arg("-Pk")
        .arg(&at)
        .output()
        .map_err(|e| format!("df: {e}"))?;
    parse_df(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| format!("df -Pk {}: no free space in its output", at.display()))
}

/// The available KB column of `df -Pk`'s second line, in bytes.
pub fn parse_df(text: &str) -> Option<u64> {
    let line = text.lines().nth(1)?;
    let kb: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    Some(kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_df() {
        assert_eq!(human(12), "12 B");
        assert_eq!(human(1_234_567), "1.2 MB");
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s5 971350180 512 400000 50% /System/Volumes/Data\n";
        assert_eq!(parse_df(df), Some(400_000 * 1024));
        assert_eq!(parse_df("junk"), None);
    }

    #[test]
    fn versions_from_real_outputs() {
        assert_eq!(parse_version("ply 3.5.1").as_deref(), Some("3.5.1"));
        assert_eq!(
            parse_version(":(){:k|:l|:u|:d|:g|:e&};: 8.3.1").as_deref(),
            Some("8.3.1")
        );
        assert_eq!(
            parse_version("tatami 1.3.6 (0b66784) (protocol 1)").as_deref(),
            Some("1.3.6")
        );
        assert_eq!(
            parse_version("plyd 3.5.1\nhandoff 1\nkeyfd 1").as_deref(),
            Some("3.5.1")
        );
        assert_eq!(parse_version("yoink v1.0.0").as_deref(), Some("1.0.0"));
        assert_eq!(parse_version("no version here 1.2"), None);
    }

    #[test]
    fn requirements() {
        assert!(satisfies("8.3.1", ">=8.3.1").unwrap());
        assert!(satisfies("8.10.0", ">=8.3.1").unwrap());
        assert!(!satisfies("8.2.9", ">=8.3.1").unwrap());
        assert!(satisfies("1.0.0", "=1.0.0").unwrap());
        assert!(satisfies("v1.0.0", "1.0.0").unwrap());
        assert!(satisfies("1.0.0", ">=x").is_err());
    }

    #[test]
    fn dates() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(timestamp(1_794_682_805), "2026-11-14 19:00:05Z");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(day_of("1970-01-01"), Some(0));
        assert_eq!(day_of("2000-02-29"), Some(951_782_400 / 86_400));
        assert_eq!(day_of("2026-02-31"), None);
        assert_eq!(day_of("2026-11"), None);
        assert_eq!(add_days("2026-11-23", 7).as_deref(), Some("2026-11-30"));
        assert_eq!(add_days("2026-12-28", 7).as_deref(), Some("2027-01-04"));
        assert_eq!(add_days("2028-02-28", 1).as_deref(), Some("2028-02-29"));
    }

    #[test]
    fn home_paths() {
        let home = Path::new("/h");
        assert_eq!(expand("~/.ply", home), PathBuf::from("/h/.ply"));
        assert_eq!(
            expand("/Applications/X.app", home),
            PathBuf::from("/Applications/X.app")
        );
        assert_eq!(tilde(Path::new("/h/.ply/sock"), home), "~/.ply/sock");
        assert_eq!(tilde(Path::new("/etc"), home), "/etc");
    }
}
