//! `cargo xtask cef-check`: is Ermine's CEF (and the Chromium behind it) current?
//!
//! Reads, over the network and without changing anything:
//! - the `cef` crate version Ermine builds with (`Cargo.lock`) and the newest one on
//!   crates.io;
//! - the newest stable CEF build for macOS arm64 and Linux x86_64 from the CEF build index
//!   (`cef-builds.spotifycdn.com/index.json`), with the Chromium version behind each;
//! - Chrome's stable releases (Google's version history API), which show whether the
//!   Chromium branch CEF builds from has a newer security release that CEF has not
//!   shipped yet.
//!
//! It also checks that `CEF_BUILD_DATE` in `crates/ermine-app/src/main.rs` (shown on
//! `ermine://version`) is the index's date for the CEF in use. Exit status 1 when a newer
//! `cef` crate is out or `CEF_BUILD_DATE` is stale; 0 otherwise (a CEF build the crate does
//! not carry yet is reported, but there is nothing to do until cef-rs ships it). The
//! downloads go through `curl`, so xtask needs no HTTP client.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

const INDEX_URL: &str = "https://cef-builds.spotifycdn.com/index.json";
const CRATE_URL: &str = "https://crates.io/api/v1/crates/cef";
/// Index platform name and Google's version-history platform name.
const PLATFORMS: [(&str, &str); 2] = [("macosarm64", "mac_arm64"), ("linux64", "linux")];

/// One build from the CEF index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    /// `156.0.14` (the index's `cef_version` up to the `+`).
    pub cef: String,
    pub chromium: String,
    /// `YYYY-MM-DD` of the minimal distribution (else of any file).
    pub date: String,
}

pub fn run() -> Result<()> {
    let root = crate::workspace_root();
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).context("reading Cargo.lock")?;
    let current = lock_version(&lock, "cef").context("no cef package in Cargo.lock")?;
    let (crate_version, current_cef) = split_crate_version(&current);
    let build_date = build_date_const(&root.join("crates/ermine-app/src/main.rs"))?;

    let index: Value = serde_json::from_slice(&curl(INDEX_URL)?).context("parsing the index")?;
    let krate: Value = serde_json::from_slice(&curl(CRATE_URL)?).context("parsing crates.io")?;
    let latest_crate = krate["crate"]["max_stable_version"]
        .as_str()
        .context("crates.io: no max_stable_version")?
        .to_string();
    let (latest_crate_version, latest_crate_cef) = split_crate_version(&latest_crate);

    let mut status = 0;
    let crate_newer = newer(latest_crate_version, crate_version);
    println!(
        "cef crate      current {crate_version} (CEF {current_cef})   latest {latest_crate_version} (CEF {latest_crate_cef})   {}",
        if crate_newer {
            "UPDATE AVAILABLE"
        } else {
            "up to date"
        }
    );
    if crate_newer {
        status = 1;
    }

    for (platform, chrome_platform) in PLATFORMS {
        let mine = find_build(&index, platform, current_cef);
        let latest = newest_stable(&index, platform)
            .with_context(|| format!("no stable {platform} build in the index"))?;
        let mine_text = match &mine {
            Some(b) => format!("CEF {} (Chromium {}, {})", b.cef, b.chromium, b.date),
            None => format!("CEF {current_cef} (not in the index)"),
        };
        let verdict = match &mine {
            Some(b) if !newer(&latest.cef, &b.cef) => "up to date".to_string(),
            _ if newer(&latest.cef, latest_crate_cef) => {
                "newer CEF; the cef crate does not carry it yet".to_string()
            }
            _ => "UPDATE AVAILABLE".to_string(),
        };
        println!(
            "{platform:<14} current {mine_text}   latest stable CEF {} (Chromium {}, {})   {verdict}",
            latest.cef, latest.chromium, latest.date
        );
        if platform == "macosarm64"
            && let Some(b) = &mine
            && b.date != build_date
        {
            println!(
                "               CEF_BUILD_DATE in crates/ermine-app/src/main.rs is {build_date}, the index says {}: update it",
                b.date
            );
            status = 1;
        }
        let chromium = mine
            .map(|b| b.chromium)
            .unwrap_or_else(|| latest.chromium.clone());
        match chrome_stable(chrome_platform) {
            Ok(versions) => println!(
                "{:<14} {}",
                "",
                chrome_verdict(&chromium, &latest.chromium, &versions)
            ),
            Err(e) => println!("{:<14} Chrome stable releases: unavailable ({e:#})", ""),
        }
    }
    if status != 0 {
        println!(
            "\nA newer CEF ships as its own patch release (docs/RELEASING.md, \"CEF updates\")."
        );
    }
    std::process::exit(status);
}

/// `curl -fsSL URL`: the body, or an error naming the URL.
fn curl(url: &str) -> Result<Vec<u8>> {
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "120", "-A"])
        .arg(concat!(
            "ermine-xtask/",
            env!("CARGO_PKG_VERSION"),
            " (cef-check; https://github.com/dhishumb/ermine)"
        ))
        .arg(url)
        .output()
        .context("running curl")?;
    if !out.status.success() {
        bail!(
            "curl {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

/// Chrome's stable versions for a platform, newest first.
fn chrome_stable(platform: &str) -> Result<Vec<String>> {
    let url = format!(
        "https://versionhistory.googleapis.com/v1/chrome/platforms/{platform}/channels/stable/versions?pageSize=50"
    );
    let v: Value = serde_json::from_slice(&curl(&url)?)?;
    Ok(chrome_versions(&v))
}

/// The `version` of each entry of a version-history answer, newest first.
pub fn chrome_versions(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = v["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["version"].as_str().map(str::to_string))
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(version_key(s)));
    out
}

/// What Chrome's stable releases say about `chromium` (the one Ermine's CEF is built from):
/// the newest on its branch (same major) and overall.
pub fn chrome_verdict(chromium: &str, latest_cef_chromium: &str, stable: &[String]) -> String {
    let major = chromium.split('.').next().unwrap_or("");
    let Some(newest) = stable.first() else {
        return "Chrome stable releases: none listed".into();
    };
    let branch = stable
        .iter()
        .find(|v| v.split('.').next() == Some(major))
        .cloned();
    let mut text = format!("Chrome stable {newest}");
    match branch {
        Some(b) if newer(&b, chromium) => {
            text.push_str(&format!(
                "; the {major} branch is at {b}: Chromium {chromium} lacks its security fixes"
            ));
            if !newer(latest_cef_chromium, chromium) {
                text.push_str(" (no CEF build has them yet)");
            }
        }
        Some(_) => text.push_str(&format!(
            "; Chromium {chromium} is current on the {major} branch"
        )),
        None => text.push_str(&format!("; Chrome no longer lists a {major} release")),
    }
    text
}

/// The version of `package` in a Cargo.lock.
pub fn lock_version(lock: &str, package: &str) -> Option<String> {
    let mut lines = lock.lines();
    while let Some(line) = lines.next() {
        if line.trim() == format!("name = \"{package}\"") {
            let next = lines.next()?;
            return Some(
                next.trim()
                    .strip_prefix("version = \"")?
                    .strip_suffix('"')?
                    .to_string(),
            );
        }
    }
    None
}

/// `156.2.0+156.0.14` -> (`156.2.0`, `156.0.14`): the crate's own version and the CEF
/// version in its build metadata.
pub fn split_crate_version(v: &str) -> (&str, &str) {
    v.split_once('+').unwrap_or((v, v))
}

/// `CEF_BUILD_DATE` from main.rs.
fn build_date_const(path: &Path) -> Result<String> {
    let src = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
    parse_build_date(&src).context("CEF_BUILD_DATE not found in crates/ermine-app/src/main.rs")
}

pub fn parse_build_date(src: &str) -> Option<String> {
    let line = src
        .lines()
        .find(|l| l.contains("const CEF_BUILD_DATE: &str = \""))?;
    let start = line.find('"')? + 1;
    let end = line[start..].find('"')? + start;
    Some(line[start..end].to_string())
}

/// Numeric parts of a dotted version (`156.0.8078.48` -> [156, 0, 8078, 48]).
fn version_key(v: &str) -> Vec<u64> {
    v.split(['.', '+']).map_while(|p| p.parse().ok()).collect()
}

/// `a` is a newer version than `b`.
fn newer(a: &str, b: &str) -> bool {
    version_key(a) > version_key(b)
}

fn build_of(entry: &Value) -> Option<Build> {
    let full = entry["cef_version"].as_str()?;
    let files = entry["files"].as_array();
    let date = files
        .into_iter()
        .flatten()
        .find(|f| f["type"] == "minimal")
        .or_else(|| files.and_then(|f| f.first()))
        .and_then(|f| f["last_modified"].as_str())
        .map(|d| d.get(..10).unwrap_or(d).to_string())
        .unwrap_or_default();
    Some(Build {
        cef: full.split('+').next()?.to_string(),
        chromium: entry["chromium_version"].as_str()?.to_string(),
        date,
    })
}

fn stable_builds<'a>(index: &'a Value, platform: &str) -> impl Iterator<Item = &'a Value> {
    index[platform]["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["channel"] == "stable")
}

/// The highest stable CEF version for `platform` (by version, not date: older branches get
/// maintenance builds after newer majors ship).
pub fn newest_stable(index: &Value, platform: &str) -> Option<Build> {
    stable_builds(index, platform)
        .filter_map(build_of)
        .max_by_key(|b| version_key(&b.cef))
}

/// The stable build of CEF `cef` (`156.0.14`) for `platform`.
pub fn find_build(index: &Value, platform: &str, cef: &str) -> Option<Build> {
    stable_builds(index, platform)
        .filter_map(build_of)
        .find(|b| b.cef == cef)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: &str = r#"{
      "linux64": {"versions": [
        {"cef_version": "156.0.14+g4fa4ab5+chromium-156.0.8078.48", "channel": "stable",
         "chromium_version": "156.0.8078.48",
         "files": [{"type": "standard", "last_modified": "2026-10-24T03:01:00.000000Z"},
                   {"type": "minimal", "last_modified": "2026-10-24T03:05:44.177000Z"}]},
        {"cef_version": "157.0.1+gabcdef0+chromium-157.0.8103.5", "channel": "beta",
         "chromium_version": "157.0.8103.5",
         "files": [{"type": "minimal", "last_modified": "2026-10-26T03:00:00.000000Z"}]},
        {"cef_version": "152.0.15+gb3d72fb+chromium-152.0.7977.169", "channel": "stable",
         "chromium_version": "152.0.7977.169",
         "files": [{"type": "minimal", "last_modified": "2026-10-25T04:28:47.715000Z"}]},
        {"cef_version": "156.0.8+g426920c+chromium-156.0.8078.48", "channel": "stable",
         "chromium_version": "156.0.8078.48",
         "files": [{"type": "minimal", "last_modified": "2026-10-23T03:20:49.652000Z"}]}
      ]},
      "macosarm64": {"versions": []}
    }"#;

    #[test]
    fn newest_stable_is_by_version_not_date() {
        let index: Value = serde_json::from_str(INDEX).unwrap();
        let b = newest_stable(&index, "linux64").unwrap();
        assert_eq!(
            b,
            Build {
                cef: "156.0.14".into(),
                chromium: "156.0.8078.48".into(),
                date: "2026-10-24".into(),
            }
        );
        assert_eq!(newest_stable(&index, "macosarm64"), None);
        assert_eq!(newest_stable(&index, "windows64"), None);
    }

    #[test]
    fn find_current_build() {
        let index: Value = serde_json::from_str(INDEX).unwrap();
        let b = find_build(&index, "linux64", "156.0.8").unwrap();
        assert_eq!(b.date, "2026-10-23");
        assert_eq!(find_build(&index, "linux64", "157.0.1"), None); // beta
    }

    #[test]
    fn crate_versions() {
        let lock = "[[package]]\nname = \"cef\"\nversion = \"156.2.0+156.0.14\"\nsource = \"x\"\n\n[[package]]\nname = \"cef-dll-sys\"\nversion = \"156.2.0+156.0.14\"\n";
        assert_eq!(
            lock_version(lock, "cef").as_deref(),
            Some("156.2.0+156.0.14")
        );
        assert_eq!(lock_version(lock, "nope"), None);
        assert_eq!(
            split_crate_version("156.2.0+156.0.14"),
            ("156.2.0", "156.0.14")
        );
        assert!(newer("156.10.0", "156.9.0"));
        assert!(!newer("156.2.0", "156.2.0"));
        assert!(newer("157.0.1", "156.0.14"));
    }

    #[test]
    fn build_date_constant() {
        let src = "/// doc\npub const CEF_BUILD_DATE: &str = \"2026-10-24\";\n";
        assert_eq!(parse_build_date(src).as_deref(), Some("2026-10-24"));
        assert_eq!(parse_build_date("fn main() {}"), None);
    }

    #[test]
    fn chrome_branch_verdict() {
        let v: Value = serde_json::from_str(
            r#"{"versions": [{"version": "156.0.8078.74"}, {"version": "157.0.8103.26"},
                             {"version": "156.0.8078.75"}]}"#,
        )
        .unwrap();
        let stable = chrome_versions(&v);
        assert_eq!(stable[0], "157.0.8103.26");
        assert_eq!(
            chrome_verdict("156.0.8078.48", "156.0.8078.48", &stable),
            "Chrome stable 157.0.8103.26; the 156 branch is at 156.0.8078.75: Chromium \
             156.0.8078.48 lacks its security fixes (no CEF build has them yet)"
        );
        assert_eq!(
            chrome_verdict("156.0.8078.75", "156.0.8078.75", &stable),
            "Chrome stable 157.0.8103.26; Chromium 156.0.8078.75 is current on the 156 branch"
        );
        assert!(chrome_verdict("150.0.1.2", "156.0.8078.75", &stable).contains("no longer"));
    }
}
