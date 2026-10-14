//! `Cargo.toml` → one app per binary target. A workspace manifest
//! without `[package]` yields nothing (its members are found by the
//! walk) but decides the target directory for them.

use std::path::{Path, PathBuf};

use toml::Value;

use crate::model::{App, AppKind, AppRole, DebugKind};

use super::rel;

/// Where `cargo build` puts this package's binaries, as a placeholder
/// the launcher expands: `$CARGO_TARGET_DIR`, else the nearest
/// workspace root's `target`, else the package's own.
pub fn target_dir(root: &Path, pkg_dir: &Path) -> PathBuf {
    if let Some(t) = std::env::var_os("CARGO_TARGET_DIR") {
        return PathBuf::from(t);
    }
    let mut d = pkg_dir.to_path_buf();
    loop {
        let m = d.join("Cargo.toml");
        if let Ok(text) = std::fs::read_to_string(&m)
            && let Ok(v) = text.parse::<Value>()
            && v.get("workspace").is_some()
        {
            return d.join("target");
        }
        if d == root {
            break;
        }
        match d.parent() {
            Some(p) if p.starts_with(root) => d = p.to_path_buf(),
            _ => break,
        }
    }
    pkg_dir.join("target")
}

/// Binary target names of a package manifest.
fn bins(dir: &Path, pkg_name: &str, doc: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(arr) = doc.get("bin").and_then(Value::as_array) {
        for b in arr {
            if let Some(n) = b.get("name").and_then(Value::as_str) {
                out.push(n.to_string());
            }
        }
    }
    let autobins = doc
        .get("package")
        .and_then(|p| p.get("autobins"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if autobins {
        if dir.join("src/main.rs").exists() && !out.iter().any(|b| b == pkg_name) {
            // `[[bin]]` with the package name and src/main.rs is the same target.
            let explicit_main = doc.get("bin").and_then(Value::as_array).is_some_and(|a| {
                a.iter()
                    .any(|b| b.get("path").and_then(Value::as_str) == Some("src/main.rs"))
            });
            if !explicit_main {
                out.insert(0, pkg_name.to_string());
            }
        }
        if let Ok(rd) = std::fs::read_dir(dir.join("src/bin")) {
            let mut names: Vec<String> = rd
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    if p.extension().is_some_and(|x| x == "rs") {
                        p.file_stem().map(|s| s.to_string_lossy().to_string())
                    } else if p.join("main.rs").exists() {
                        p.file_name().map(|s| s.to_string_lossy().to_string())
                    } else {
                        None
                    }
                })
                .collect();
            names.sort();
            for n in names {
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
    }
    out
}

pub fn detect(root: &Path, path: &Path) -> anyhow::Result<Vec<App>> {
    let text = std::fs::read_to_string(path)?;
    let doc: Value = text
        .parse()
        .map_err(|e| anyhow::anyhow!("Cargo.toml: {e}"))?;
    let dir = path.parent().unwrap_or(root);
    let Some(pkg) = doc.get("package") else {
        return Ok(Vec::new());
    };
    let Some(pkg_name) = pkg.get("name").and_then(Value::as_str) else {
        return Ok(Vec::new());
    };
    let bins = bins(dir, pkg_name, &doc);
    let target = target_dir(root, dir);
    let target_rel = rel(root, &target);
    // The launcher expands `{target_dir}` to the absolute path; the stored
    // commands stay relative so a moved checkout still works.
    let _ = target_rel;
    let mut apps = Vec::new();
    for bin in &bins {
        let id = if bin == pkg_name {
            pkg_name.to_string()
        } else {
            format!("{pkg_name}:{bin}")
        };
        let mut app = App::new(id.clone(), rel(root, dir), AppKind::Rust);
        app.name = id;
        app.role = AppRole::Task;
        app.run = ["cargo", "run", "-p", pkg_name, "--bin", bin]
            .iter()
            .map(|s| s.to_string())
            .collect();
        app.test = ["cargo", "test", "-p", pkg_name]
            .iter()
            .map(|s| s.to_string())
            .collect();
        app.debug_pre = ["cargo", "build", "-p", pkg_name, "--bin", bin]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let program = format!("{{target_dir}}/debug/{bin}");
        app.debug = vec![program.clone()];
        app.debug_program = Some(program);
        app.debug_kind = DebugKind::Lldb;
        apps.push(app);
    }
    Ok(apps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bins_from_main_bin_table_and_src_bin() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        std::fs::create_dir_all(d.join("src/bin/tool")).unwrap();
        std::fs::write(d.join("src/main.rs"), "").unwrap();
        std::fs::write(d.join("src/bin/extra.rs"), "").unwrap();
        std::fs::write(d.join("src/bin/tool/main.rs"), "").unwrap();
        let doc: Value = "[package]\nname='p'\n[[bin]]\nname='named'\npath='src/x.rs'\n"
            .parse()
            .unwrap();
        assert_eq!(bins(d, "p", &doc), vec!["p", "named", "extra", "tool"]);
        let doc: Value = "[package]\nname='p'\nautobins=false\n".parse().unwrap();
        assert!(bins(d, "p", &doc).is_empty());
    }

    #[test]
    fn target_dir_prefers_workspace_root() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        std::fs::create_dir_all(root.join("crates/a")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=['crates/*']\n",
        )
        .unwrap();
        std::fs::write(root.join("crates/a/Cargo.toml"), "[package]\nname='a'\n").unwrap();
        // CARGO_TARGET_DIR may be set by the harness; only check the fallback shape.
        if std::env::var_os("CARGO_TARGET_DIR").is_none() {
            assert_eq!(
                target_dir(root, &root.join("crates/a")),
                root.join("target")
            );
        }
    }
}
