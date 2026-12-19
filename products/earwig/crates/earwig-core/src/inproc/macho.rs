//! Will a program load `DYLD_INSERT_LIBRARIES`? macOS ignores (and
//! removes) the variable for programs it protects (System Integrity
//! Protection: `/usr/bin`, `/bin`, `/System`, ...), for setuid programs,
//! and for programs signed with the hardened runtime unless they carry
//! the `com.apple.security.cs.allow-dyld-environment-variables`
//! entitlement. This reads the program's code signature to tell.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// What macOS will do with `DYLD_INSERT_LIBRARIES` for one program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DyldPolicy {
    /// It loads the library.
    Allowed,
    /// It drops the variable; the reason, in one line.
    Ignored(String),
    /// Could not tell (not found, not a Mach-O file, unreadable).
    Unknown(String),
}

impl DyldPolicy {
    pub fn allowed(&self) -> bool {
        matches!(self, DyldPolicy::Allowed)
    }
}

/// Paths System Integrity Protection covers (`/usr/local` is not).
pub fn is_protected_path(p: &Path) -> bool {
    let s = p.to_string_lossy();
    if s.starts_with("/usr/local/") {
        return false;
    }
    ["/System/", "/usr/", "/bin/", "/sbin/", "/Library/Apple/"]
        .iter()
        .any(|pre| s.starts_with(pre))
}

/// Find `name` on `PATH` (as the shell would), or take it as a path.
pub fn resolve_program(name: &str, path_var: Option<&str>, cwd: Option<&Path>) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        let p = match (p.is_absolute(), cwd) {
            (false, Some(c)) => c.join(p),
            _ => p,
        };
        return p.is_file().then_some(p);
    }
    let paths = path_var
        .map(str::to_string)
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    paths
        .split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(name))
        .find(|p| {
            use std::os::unix::fs::PermissionsExt;
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

const CS_RUNTIME: u32 = 0x0001_0000;
const CS_RESTRICT: u32 = 0x0000_0800;
const ALLOW_DYLD: &str = "com.apple.security.cs.allow-dyld-environment-variables";

/// Code-signing facts of one Mach-O slice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signature {
    pub signed: bool,
    pub flags: u32,
    pub allow_dyld: bool,
}

/// Parse an embedded code signature (a SuperBlob). Never panics.
pub fn parse_signature(blob: &[u8]) -> Signature {
    let mut s = Signature::default();
    if be32(blob, 0) != Some(0xfade_0cc0) {
        return s;
    }
    s.signed = true;
    let count = be32(blob, 8).unwrap_or(0).min(64) as usize;
    for i in 0..count {
        let Some(off) = be32(blob, 12 + i * 8 + 4).map(|o| o as usize) else {
            break;
        };
        match be32(blob, off) {
            Some(0xfade_0c02) => {
                // CodeDirectory: flags at +12. Several (alternate hashes)
                // carry the same flags.
                s.flags |= be32(blob, off + 12).unwrap_or(0);
            }
            Some(0xfade_7171) => {
                let len = be32(blob, off + 4).unwrap_or(0) as usize;
                let end = (off + len).min(blob.len());
                if off + 8 <= end {
                    let xml = String::from_utf8_lossy(&blob[off + 8..end]);
                    if let Some(i) = xml.find(ALLOW_DYLD) {
                        let after = &xml[i + ALLOW_DYLD.len()..];
                        let after = after.trim_start_matches(|c: char| c != '<');
                        // </key> then the value.
                        let after = after.strip_prefix("</key>").unwrap_or(after).trim_start();
                        s.allow_dyld = after.starts_with("<true/>");
                    }
                }
            }
            _ => {}
        }
    }
    s
}

/// Read the code signature of the slice this machine would run.
pub fn read_signature(path: &Path) -> Result<Option<Signature>, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut head = vec![0u8; 4096];
    let n = f.read(&mut head).map_err(|e| e.to_string())?;
    head.truncate(n);
    let magic = be32(&head, 0).ok_or("too short")?;
    let mut base: u64 = 0;
    if magic == 0xcafe_babe || magic == 0xcafe_babf {
        // Universal: pick this machine's architecture.
        let want: u32 = if cfg!(target_arch = "aarch64") {
            0x0100_000c
        } else {
            0x0100_0007
        };
        let wide = magic == 0xcafe_babf;
        let count = be32(&head, 4).unwrap_or(0).min(16) as usize;
        let step = if wide { 32 } else { 20 };
        let mut found = None;
        for i in 0..count {
            let at = 8 + i * step;
            if be32(&head, at) == Some(want) {
                found = if wide {
                    let hi = u64::from(be32(&head, at + 8).unwrap_or(0));
                    let lo = u64::from(be32(&head, at + 12).unwrap_or(0));
                    Some((hi << 32) | lo)
                } else {
                    be32(&head, at + 8).map(u64::from)
                };
                break;
            }
        }
        base = found.ok_or("no slice for this machine")?;
        f.seek(SeekFrom::Start(base)).map_err(|e| e.to_string())?;
        head = vec![0u8; 4096];
        let n = f.read(&mut head).map_err(|e| e.to_string())?;
        head.truncate(n);
    }
    let m = le32(&head, 0).ok_or("too short")?;
    let hdr = match m {
        0xfeed_facf => 32,
        0xfeed_face => 28,
        _ => return Err("not a Mach-O program".into()),
    };
    let ncmds = le32(&head, 16).unwrap_or(0) as usize;
    let sizeofcmds = le32(&head, 20).unwrap_or(0) as usize;
    if hdr + sizeofcmds > head.len() {
        let mut more = vec![0u8; hdr + sizeofcmds.min(1 << 20)];
        f.seek(SeekFrom::Start(base)).map_err(|e| e.to_string())?;
        let n = f.read(&mut more).map_err(|e| e.to_string())?;
        more.truncate(n);
        head = more;
    }
    let mut at = hdr;
    for _ in 0..ncmds.min(4096) {
        let Some(cmd) = le32(&head, at) else { break };
        let size = le32(&head, at + 4).unwrap_or(0) as usize;
        if size < 8 {
            break;
        }
        if cmd == 0x1d {
            let off = u64::from(le32(&head, at + 8).unwrap_or(0));
            let len = (le32(&head, at + 12).unwrap_or(0) as usize).min(4 << 20);
            let mut blob = vec![0u8; len];
            f.seek(SeekFrom::Start(base + off))
                .map_err(|e| e.to_string())?;
            f.read_exact(&mut blob).map_err(|e| e.to_string())?;
            return Ok(Some(parse_signature(&blob)));
        }
        at += size;
    }
    Ok(None)
}

/// What macOS will do with `DYLD_INSERT_LIBRARIES` for the program at
/// `path`. Scripts are judged by their interpreter (`#!/bin/sh` is
/// protected, so is `/usr/bin/env`).
pub fn dyld_policy(path: &Path) -> DyldPolicy {
    dyld_policy_depth(path, 0)
}

fn dyld_policy_depth(path: &Path, depth: u32) -> DyldPolicy {
    let shown = path.display();
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if is_protected_path(&real) {
        return DyldPolicy::Ignored(format!(
            "{shown} is protected by macOS (System Integrity Protection), which drops DYLD_INSERT_LIBRARIES"
        ));
    }
    let Ok(meta) = std::fs::metadata(&real) else {
        return DyldPolicy::Unknown(format!("{shown} not found"));
    };
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o6000 != 0 {
            return DyldPolicy::Ignored(format!(
                "{shown} is setuid/setgid, so macOS drops DYLD_INSERT_LIBRARIES"
            ));
        }
    }
    let mut head = [0u8; 512];
    let n = File::open(&real)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    if head[..n].starts_with(b"#!") && depth < 3 {
        let line = String::from_utf8_lossy(&head[2..n]);
        let line = line.lines().next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        let interp = parts.next().unwrap_or("");
        let interp_path = Path::new(interp);
        if is_protected_path(interp_path) {
            return DyldPolicy::Ignored(format!(
                "{shown} starts through {interp}, which macOS protects; it drops DYLD_INSERT_LIBRARIES before the program runs"
            ));
        }
        return dyld_policy_depth(interp_path, depth + 1);
    }
    match read_signature(&real) {
        Err(e) => DyldPolicy::Unknown(format!("{shown}: {e}")),
        Ok(None) => DyldPolicy::Allowed,
        Ok(Some(sig)) => {
            if sig.flags & CS_RESTRICT != 0 {
                DyldPolicy::Ignored(format!(
                    "{shown} is signed as restricted, so macOS drops DYLD_INSERT_LIBRARIES"
                ))
            } else if sig.flags & CS_RUNTIME != 0 && !sig.allow_dyld {
                DyldPolicy::Ignored(format!(
                    "{shown} is signed with the hardened runtime without the allow-dyld-environment-variables entitlement, so macOS ignores DYLD_INSERT_LIBRARIES"
                ))
            } else {
                DyldPolicy::Allowed
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn protected_and_scripts() {
        assert!(!dyld_policy(Path::new("/bin/sh")).allowed());
        assert!(!dyld_policy(Path::new("/usr/bin/env")).allowed());
        assert!(is_protected_path(Path::new("/usr/bin/python3")));
        assert!(!is_protected_path(Path::new("/usr/local/bin/node")));
        let dir = std::env::temp_dir().join(format!("earwig-macho-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sh = dir.join("run.sh");
        std::fs::write(&sh, "#!/bin/sh\nexec python3 app.py\n").unwrap();
        match dyld_policy(&sh) {
            DyldPolicy::Ignored(why) => assert!(why.contains("/bin/sh"), "{why}"),
            p => panic!("{p:?}"),
        }
        let env = dir.join("tool");
        std::fs::write(&env, "#!/usr/bin/env python3\n").unwrap();
        assert!(!dyld_policy(&env).allowed());
        assert!(matches!(
            dyld_policy(&dir.join("missing")),
            DyldPolicy::Unknown(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn this_test_binary_allows_it() {
        // Built by cargo: linker-signed ad hoc, no hardened runtime.
        let me = std::env::current_exe().unwrap();
        assert_eq!(dyld_policy(&me), DyldPolicy::Allowed);
        let sig = read_signature(&me).unwrap().unwrap();
        assert!(sig.signed);
        assert_eq!(sig.flags & CS_RUNTIME, 0);
    }

    #[test]
    fn signature_blobs() {
        // A SuperBlob with a CodeDirectory (runtime flag) and entitlements.
        let ent = format!("<?xml?><plist><dict><key>{ALLOW_DYLD}</key>\n\t<true/></dict></plist>");
        let mut cd = vec![0u8; 44];
        cd[..4].copy_from_slice(&0xfade_0c02u32.to_be_bytes());
        cd[12..16].copy_from_slice(&CS_RUNTIME.to_be_bytes());
        let mut eb = 0xfade_7171u32.to_be_bytes().to_vec();
        eb.extend_from_slice(&((8 + ent.len()) as u32).to_be_bytes());
        eb.extend_from_slice(ent.as_bytes());
        let mut blob = 0xfade_0cc0u32.to_be_bytes().to_vec();
        let head = 12 + 2 * 8;
        let total = head + cd.len() + eb.len();
        blob.extend_from_slice(&(total as u32).to_be_bytes());
        blob.extend_from_slice(&2u32.to_be_bytes());
        for (ty, off) in [(0u32, head), (5u32, head + cd.len())] {
            blob.extend_from_slice(&ty.to_be_bytes());
            blob.extend_from_slice(&(off as u32).to_be_bytes());
        }
        blob.extend_from_slice(&cd);
        blob.extend_from_slice(&eb);
        let s = parse_signature(&blob);
        assert!(s.signed && s.allow_dyld);
        assert_eq!(s.flags & CS_RUNTIME, CS_RUNTIME);
        // Garbage never panics.
        for n in 0..blob.len() {
            let _ = parse_signature(&blob[..n]);
        }
        assert!(!parse_signature(b"nonsense").signed);
    }
}
