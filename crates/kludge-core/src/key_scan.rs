//! Source-scan key guard: no tab binds a bare `Space`.
//!
//! `Space` is the global `<leader>` (`kludge_tab_api::leader`) in every
//! tab. A tab that also bound it would toggle on the replayed leader of
//! every non-chord key - the mess the uniform-leader change removed. So
//! this reads every line of `crates/*/src` and fails on a `Char(' ')`
//! used as a key *pattern*: before a `=>`, in a `matches!(..)`, an
//! `if let .. =` or an `==` comparison. A `Char(' ')` built as a value
//! (a test pressing Space, the keymap parser's `"space" =>
//! KeyCode::Char(' ')`) is not a binding.
//!
//! Skipped: comment lines, this file's own test fixtures, and
//! `kludge-buffer` (the vim buffer, where
//! Space is a motion and `f<Space>` finds a space). `vendor/` (edtui) is
//! outside `crates/`. The leader itself compares against its configured
//! key (`KeyCode::Char(self.key)`), never the literal.

use std::path::{Path, PathBuf};

/// Crates whose Space is text or a motion, not a binding.
const SKIP_CRATES: &[&str] = &["kludge-buffer"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Whether `line` uses `Char(' ')` as a key pattern.
fn binds_space(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with("//") {
        return false;
    }
    let Some(at) = line.find("Char(' ')") else {
        return false;
    };
    let (before, after) = line.split_at(at);
    after.contains("=>")
        || before.contains("matches!(")
        || (before.contains("if let") && after.contains(" = "))
        || before.contains("==")
        || after.contains("==")
}

/// Every `file:line: text` that binds a bare Space.
fn offenders(crates: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for e in std::fs::read_dir(crates).expect("crates/ dir").flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if SKIP_CRATES.contains(&name.as_str()) {
            continue;
        }
        rust_files(&e.path().join("src"), &mut files);
    }
    files.sort();
    let mut out = Vec::new();
    for p in files {
        // This file's own fixtures are bindings on purpose.
        if p.ends_with("kludge-core/src/key_scan.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        for (i, line) in text.lines().enumerate() {
            if binds_space(line) {
                out.push(format!("{}:{}: {}", p.display(), i + 1, line.trim()));
            }
        }
    }
    out
}

#[test]
fn no_bare_space_bindings() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let found = offenders(&crates);
    assert!(
        found.is_empty(),
        "a tab binds a bare Space (the leader) - move it to `t` / `m` / `Enter`:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_scanner_tells_a_binding_from_a_value() {
    for bound in [
        "            KeyCode::Char(' ') => self.toggle_mark(),",
        "            KeyCode::Char(' ') | KeyCode::Left => x,",
        "        if matches!(key.code, KeyCode::Char(' ')) {",
        "        if let KeyCode::Char(' ') = key.code {",
        "        if key.code == KeyCode::Char(' ') {",
    ] {
        assert!(binds_space(bound), "{bound}");
    }
    for value in [
        "        press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);",
        "        \"space\" => KeyCode::Char(' '),",
        "        // KeyCode::Char(' ') => old binding",
        "            KeyCode::Char('t') => self.toggle(),",
    ] {
        assert!(!binds_space(value), "{value}");
    }
}
