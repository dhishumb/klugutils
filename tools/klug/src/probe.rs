//! What klug asks the OS about, behind a trait so tests never call
//! `security` or `codesign`.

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
}

/// The real machine.
pub struct System;

impl Probe for System {
    fn keychain_item_exists(&self, service: &str, account: &str) -> Result<bool> {
        if !cfg!(target_os = "macos") {
            return Err("no Keychain on this platform".to_string());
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
    use super::parse_codesign;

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
