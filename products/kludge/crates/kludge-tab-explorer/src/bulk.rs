//! Bulk rename (`r` with marked entries): the marked names in a scratch
//! vim buffer, one per line; `:wq` applies the renames.
//!
//! The rule, checked before anything moves:
//!
//! - one line per entry - a deleted (or added) line is refused: no
//!   deletes from rename;
//! - a line is a plain name (not empty, no `/`, not `.` / `..`);
//! - no two entries may end up with the same path, and a new name may not
//!   take a path that exists and is not itself being renamed away.
//!
//! Then every changed entry moves to a temporary name first and on to its
//! new name second, so swaps (`a` <-> `b`) and chains work.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

/// The buffer's text for `paths`: their names, one per line.
pub fn buffer_text(paths: &[PathBuf]) -> String {
    let mut s = paths
        .iter()
        .map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("\n");
    s.push('\n');
    s
}

/// The renames `text` asks for: `(from, to)` for every changed line, or
/// why nothing may move.
pub fn plan(paths: &[PathBuf], text: &str) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let lines: Vec<&str> = text
        .strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .collect();
    let lines: Vec<&str> = if text.is_empty() { Vec::new() } else { lines };
    if lines.len() != paths.len() {
        return Err(format!(
            "{} name(s) for {} entr{}: one line per entry - no deletes from rename",
            lines.len(),
            paths.len(),
            if paths.len() == 1 { "y" } else { "ies" }
        ));
    }
    let mut out = Vec::new();
    let mut targets: HashSet<PathBuf> = HashSet::new();
    let sources: HashSet<&PathBuf> = paths.iter().collect();
    for (i, (from, line)) in paths.iter().zip(&lines).enumerate() {
        let name = line.trim_end_matches('\r');
        if name.trim().is_empty() {
            return Err(format!(
                "line {}: empty name - no deletes from rename",
                i + 1
            ));
        }
        if name.contains('/') || name == "." || name == ".." {
            return Err(format!("line {}: `{name}` is not a plain name", i + 1));
        }
        let to = from.with_file_name(name);
        if !targets.insert(to.clone()) {
            return Err(format!("line {}: `{name}` is given twice", i + 1));
        }
        if to != *from {
            out.push((from.clone(), to));
        }
    }
    for (_, to) in &out {
        if fs::symlink_metadata(to).is_ok() && !sources.contains(to) {
            return Err(format!(
                "`{}` exists: nothing renamed",
                to.file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_default()
            ));
        }
    }
    Ok(out)
}

/// Apply `renames` (from [`plan`]) in two phases. Returns how many moved;
/// on an error the moves done so far are rolled back as far as possible.
pub fn apply(renames: &[(PathBuf, PathBuf)]) -> Result<usize, String> {
    let tag = format!(".kludge-rename-{}", std::process::id());
    let mut staged: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();
    for (i, (from, to)) in renames.iter().enumerate() {
        let tmp = from.with_file_name(format!("{tag}-{i}"));
        if let Err(e) = fs::rename(from, &tmp) {
            for (f, t, _) in staged.iter().rev() {
                let _ = fs::rename(t, f);
            }
            return Err(format!("{}: {e}", from.display()));
        }
        staged.push((from.clone(), tmp, to.clone()));
    }
    let mut done = 0;
    for (from, tmp, to) in &staged {
        if let Err(e) = fs::rename(tmp, to) {
            let _ = fs::rename(tmp, from);
            return Err(format!(
                "{} -> {}: {e} ({done} renamed)",
                from.display(),
                to.display()
            ));
        }
        done += 1;
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str, files: &[&str]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kludge-bulk-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        for f in files {
            fs::write(d.join(f), f).unwrap();
        }
        d
    }

    #[test]
    fn renames_apply_including_a_swap() {
        let d = dir("swap", &["a", "b", "c"]);
        let paths: Vec<PathBuf> = ["a", "b", "c"].iter().map(|f| d.join(f)).collect();
        assert_eq!(buffer_text(&paths), "a\nb\nc\n");
        let plan = plan(&paths, "b\na\nc2\n").unwrap();
        assert_eq!(plan.len(), 3);
        assert_eq!(apply(&plan).unwrap(), 3);
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "b");
        assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "a");
        assert_eq!(fs::read_to_string(d.join("c2")).unwrap(), "c");
        assert!(!d.join("c").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn deleted_lines_collisions_and_bad_names_are_refused() {
        let d = dir("refuse", &["a", "b", "other"]);
        let paths: Vec<PathBuf> = ["a", "b"].iter().map(|f| d.join(f)).collect();
        let e = plan(&paths, "a\n").unwrap_err();
        assert!(e.contains("no deletes from rename"), "{e}");
        assert!(plan(&paths, "a\n\n").unwrap_err().contains("empty name"));
        assert!(plan(&paths, "x\nx\n").unwrap_err().contains("given twice"));
        assert!(plan(&paths, "x/y\nb\n").unwrap_err().contains("plain name"));
        let e = plan(&paths, "other\nb\n").unwrap_err();
        assert!(e.contains("`other` exists"), "{e}");
        // Nothing moved.
        for f in ["a", "b", "other"] {
            assert!(d.join(f).exists());
        }
        assert!(
            plan(&paths, "a\nb\n").unwrap().is_empty(),
            "unchanged: no renames"
        );
        let _ = fs::remove_dir_all(&d);
    }
}
