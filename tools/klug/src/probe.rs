//! What klug asks the OS about, behind a trait so tests never call
//! `security`, `codesign` or plyd, and never create a certificate.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::util::Result;

pub trait Probe {
    /// Whether a Keychain item with this service and account exists. Only
    /// existence: never its value.
    fn keychain_item_exists(&self, service: &str, account: &str) -> Result<bool>;

    /// The code signature's authority (`ply-codesign`), `adhoc` or
    /// `unsigned`; None where there is no code signing.
    fn signature(&self, path: &Path) -> Option<String>;

    /// The code-signing identities in the keychain search list, by name,
    /// with whether each is valid (trusted) for code signing. Certificates
    /// only: no password item is read.
    fn identities(&self) -> Result<Vec<(String, bool)>>;

    /// The SHA-1 of the valid code-signing identity `name`'s certificate
    /// (what `certificate leaf = H"…"` names); None when there is none.
    fn identity_sha1(&self, _name: &str) -> Option<String> {
        None
    }

    /// Creates the self-signed code-signing identity `name` in the login
    /// keychain with `script` (tools/klug/scripts/identity-create.sh; one
    /// password prompt).
    fn create_identity(&self, name: &str, script: &Path) -> Result<()>;

    /// Removes the identity `name` (certificate, private key and its trust
    /// setting) from the login keychain.
    fn delete_identity(&self, name: &str) -> Result<()>;

    /// Whether plyd still runs a shell started before `before` (unix
    /// seconds), asked with `<ply> daemon shells --before <before> --json`
    /// and `env` over klug's environment; None when it can't say.
    fn ply_shells_before(&self, ply: &Path, before: i64, env: &[(String, String)]) -> Option<bool>;
}

/// The real machine.
pub struct System;

impl Probe for System {
    fn keychain_item_exists(&self, service: &str, account: &str) -> Result<bool> {
        if !cfg!(target_os = "macos") {
            return Err("no Keychain on this platform".to_string());
        }
        // A scratch run (KLUG_SCRATCH=1) never asks the login keychain: the
        // items klug.toml names are the real stores' (`db-key`), which a
        // scratch HOME doesn't have (its stores' are `db-key-<hash>`), and
        // a scratch run must not look them up at all.
        if std::env::var("KLUG_SCRATCH").as_deref() == Ok("1") {
            return Ok(false);
        }
        // Attributes only: no -w, no -g, and the output is discarded.
        let status = Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-a", account])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("security: {e}"))?;
        match status.code() {
            Some(0) => Ok(true),
            Some(44) => Ok(false), // errSecItemNotFound
            other => Err(format!(
                "security find-generic-password -s {service} -a {account}: exit {other:?}"
            )),
        }
    }

    fn signature(&self, path: &Path) -> Option<String> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let out = Command::new("/usr/bin/codesign")
            .arg("-dvv")
            .arg(path)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        Some(parse_codesign(&format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )))
    }

    fn identities(&self) -> Result<Vec<(String, bool)>> {
        if !cfg!(target_os = "macos") {
            return Ok(Vec::new());
        }
        let out = Self::security(&["find-identity", "-p", "codesigning"])?;
        if !out.status.success() {
            return Err(format!(
                "security find-identity: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(parse_identities(&String::from_utf8_lossy(&out.stdout)))
    }

    fn identity_sha1(&self, name: &str) -> Option<String> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let out = Self::security(&["find-identity", "-v", "-p", "codesigning"]).ok()?;
        if !out.status.success() {
            return None;
        }
        identity_hash(&String::from_utf8_lossy(&out.stdout), name)
    }

    fn create_identity(&self, name: &str, script: &Path) -> Result<()> {
        Self::not_scratch()?;
        // The script prompts (the trust setting asks for the password), so
        // it keeps the terminal.
        let status = Command::new("/bin/bash")
            .arg(script)
            .arg(name)
            .status()
            .map_err(|e| format!("{}: {e}", script.display()))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{} {name} failed", script.display()))
        }
    }

    fn delete_identity(&self, name: &str) -> Result<()> {
        Self::not_scratch()?;
        let home = klug_paths::passwd_home().ok_or("no home in the password database")?;
        let login = home.join("Library/Keychains/login.keychain-db");
        let login = login.to_string_lossy();
        // -t also removes the user trust setting add-trusted-cert made.
        let out = Self::security(&["delete-identity", "-c", name, "-t", &login])?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "security delete-identity -c {name}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }

    fn ply_shells_before(&self, ply: &Path, before: i64, env: &[(String, String)]) -> Option<bool> {
        // Read-only, and it never starts a daemon (products/ply/crates/
        // ply-gui/src/cli.rs `shells`). Nothing is added to the
        // environment: a real run reaches the user's plyd where ply finds
        // it, a scratch run (env from KLUG_SCRATCH's caller) the scratch one.
        let mut cmd = Command::new(ply);
        cmd.args([
            "daemon",
            "shells",
            "--before",
            &before.to_string(),
            "--json",
        ]);
        for (k, v) in env {
            cmd.env(k, v);
        }
        match crate::util::capture(cmd, std::time::Duration::from_secs(20)) {
            Ok((true, text)) => parse_ply_shells(&text),
            _ => None,
        }
    }
}

impl System {
    fn security(args: &[&str]) -> Result<std::process::Output> {
        Command::new("/usr/bin/security")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("security {}: {e}", args.join(" ")))
    }

    /// Refuses a keychain change from a scratch run (KLUG_SCRATCH=1): no
    /// certificate is ever made or removed for one.
    fn not_scratch() -> Result<()> {
        if std::env::var("KLUG_SCRATCH").as_deref() == Ok("1") {
            return Err("KLUG_SCRATCH=1: no certificate is made or removed".to_string());
        }
        if !cfg!(target_os = "macos") {
            return Err("no code signing on this platform".to_string());
        }
        Ok(())
    }
}

/// `security find-identity -p codesigning` output to (name, valid). An
/// identity in the "Valid identities only" part is valid.
pub fn parse_identities(text: &str) -> Vec<(String, bool)> {
    let mut all: Vec<(String, bool)> = Vec::new();
    let mut valid_part = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Valid identities only") {
            valid_part = true;
            continue;
        }
        if t.starts_with("Matching identities") || t.starts_with("Policy:") {
            valid_part = false;
            continue;
        }
        // `1) 0A1B... "name" (CSSMERR_TP_NOT_TRUSTED)`
        let Some((num, rest)) = t.split_once(") ") else {
            continue;
        };
        if num.parse::<u32>().is_err() {
            continue;
        }
        let Some(start) = rest.find('"') else {
            continue;
        };
        let Some(len) = rest[start + 1..].find('"') else {
            continue;
        };
        let name = rest[start + 1..start + 1 + len].to_string();
        match all.iter_mut().find(|(n, _)| *n == name) {
            Some(e) => e.1 |= valid_part,
            None => all.push((name, valid_part)),
        }
    }
    all
}

/// The SHA-1 of identity `name` in `security find-identity -v` output
/// (`1) 0A1B… "name"`); None when it is missing or named twice.
pub fn identity_hash(text: &str, name: &str) -> Option<String> {
    let quoted = format!("\"{name}\"");
    let mut found: Vec<String> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        let Some((num, rest)) = t.split_once(") ") else {
            continue;
        };
        if num.parse::<u32>().is_err() {
            continue;
        }
        let Some((hash, label)) = rest.split_once(' ') else {
            continue;
        };
        if label.trim() == quoted
            && hash.len() == 40
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && !found.iter().any(|h| h.eq_ignore_ascii_case(hash))
        {
            found.push(hash.to_string());
        }
    }
    (found.len() == 1).then(|| found.remove(0))
}

/// `ply daemon shells --json` to "a shell from before is still running":
/// false when plyd isn't running or counts none, true when it counts some,
/// None for anything else (unknown is never safe to act on).
pub fn parse_ply_shells(text: &str) -> Option<bool> {
    let line = text
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))?;
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v.get("running")?.as_bool()? {
        Some(v.get("count")?.as_u64()? > 0)
    } else {
        Some(false)
    }
}

/// `codesign -dvv` output to an authority, `adhoc` or `unsigned`.
pub fn parse_codesign(text: &str) -> String {
    if let Some(a) = text.lines().find_map(|l| l.strip_prefix("Authority=")) {
        return a.trim().to_string();
    }
    if text.lines().any(|l| l.trim() == "Signature=adhoc") {
        return "adhoc".to_string();
    }
    "unsigned".to_string()
}

#[cfg(test)]
mod tests {
    use super::{identity_hash, parse_codesign, parse_identities, parse_ply_shells};

    #[test]
    fn identity_hashes() {
        let h = "D6A0FE2C00112233445566778899AABBCCDDEEFF";
        let text = format!(
            "  1) {h} \"klugutils-codesign\"\n  2) 0011223344556677889900112233445566778899 \"klugutils-codesign-old\"\n     2 valid identities found\n"
        );
        assert_eq!(
            identity_hash(&text, "klugutils-codesign").as_deref(),
            Some(h)
        );
        assert_eq!(identity_hash(&text, "nope"), None);
        // Two certificates with one name: no answer, so no grant.
        let twice =
            format!("{text}  3) 1111111111111111111111111111111111111111 \"klugutils-codesign\"\n");
        assert_eq!(identity_hash(&twice, "klugutils-codesign"), None);
    }

    #[test]
    fn ply_shell_answers() {
        let j = |running: bool, count: u64| {
            format!(
                "{{\"running\":{running},\"socket\":\"/h/.ply/run/sock\",\"before\":7,\"count\":{count},\"shells\":[]}}"
            )
        };
        assert_eq!(parse_ply_shells(&j(true, 2)), Some(true));
        assert_eq!(parse_ply_shells(&j(true, 0)), Some(false));
        assert_eq!(parse_ply_shells(&j(false, 0)), Some(false));
        assert_eq!(
            parse_ply_shells("plyd is 3.11.1 and this ply is 3.12.0"),
            None
        );
        assert_eq!(parse_ply_shells("{\"count\":0}"), None);
    }

    #[test]
    fn identity_listings() {
        let text = "\nPolicy: Code Signing\n  Matching identities\n  1) 0A1B2C \"ply-codesign\"\n  2) 3D4E5F \"old-codesign\" (CSSMERR_TP_NOT_TRUSTED)\n     2 identities found\n\n  Valid identities only\n  1) 0A1B2C \"ply-codesign\"\n     1 valid identities found\n";
        assert_eq!(
            parse_identities(text),
            [
                ("ply-codesign".to_string(), true),
                ("old-codesign".to_string(), false)
            ]
        );
        assert!(parse_identities("     0 identities found\n").is_empty());
    }

    #[test]
    fn codesign_outputs() {
        assert_eq!(
            parse_codesign("Identifier=kludge\nSignature size=1653\nAuthority=kludge-codesign\n"),
            "kludge-codesign"
        );
        assert_eq!(
            parse_codesign("Identifier=yoink-64ff\nSignature=adhoc\n"),
            "adhoc"
        );
        assert_eq!(
            parse_codesign("/x: code object is not signed at all\n"),
            "unsigned"
        );
    }
}
