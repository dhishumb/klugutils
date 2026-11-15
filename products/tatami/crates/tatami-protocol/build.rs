//! Stamp the build with the git commit it came from, so `--version` and
//! `ping` can tell two builds of the same release apart (`1.0.0 (db350f2)`,
//! `db350f2+` when the tree had uncommitted changes). Outside a git
//! checkout the suffix is empty and the version is the bare number.

use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut suffix = String::new();
    if let Some(hash) = git(dir, &["rev-parse", "--short", "HEAD"]).filter(|h| !h.is_empty()) {
        let dirty = git(dir, &["status", "--porcelain", "--untracked-files=no"])
            .is_some_and(|s| !s.is_empty());
        suffix = format!(" ({hash}{})", if dirty { "+" } else { "" });
    }
    println!("cargo:rustc-env=TATAMI_BUILD_SUFFIX={suffix}");
    // Rebuild when the commit moves: HEAD itself, and the branch it points at.
    if let Some(git_dir) = git(dir, &["rev-parse", "--git-dir"]) {
        let git_dir = dir.join(git_dir);
        println!("cargo:rerun-if-changed={}", git_dir.join("HEAD").display());
        if let Ok(head) = std::fs::read_to_string(git_dir.join("HEAD"))
            && let Some(r) = head.trim().strip_prefix("ref: ")
        {
            println!("cargo:rerun-if-changed={}", git_dir.join(r).display());
        }
        println!("cargo:rerun-if-changed={}", git_dir.join("index").display());
    }
}
