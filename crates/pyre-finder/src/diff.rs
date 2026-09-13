//! Shell pipelines that show a diff in a pane, with the best viewer on
//! this machine: `delta` (side-by-side, paged), else `bat -l diff`,
//! else `less -R`. Shared by the GUI's `diff` command and the AI
//! sidecar's `/diff`.

/// What to diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffSource {
    /// `git diff <args>` in the pane's directory (`--cached`, revs, paths).
    Git(Vec<String>),
    /// Two files.
    Files(String, String),
    /// A unified-diff file.
    Patch(String),
}

/// POSIX single-quote escaping.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Which viewer the pipeline will use, by name, for messages.
pub fn viewer_name() -> &'static str {
    if crate::which_on_path("delta") {
        "delta"
    } else if crate::which_on_path("bat") {
        "bat"
    } else {
        "less"
    }
}

/// `["sh", "-c", pipeline]` for the daemon's pane command. The command
/// exits when the pager does, which closes the pane. An empty git diff
/// says so and waits for Enter instead of flashing an empty pane.
pub fn viewer_argv(src: &DiffSource, side_by_side: bool) -> Vec<String> {
    let viewer = viewer_name();
    let sbs = if side_by_side && viewer == "delta" {
        " --side-by-side"
    } else {
        ""
    };
    let pager = match viewer {
        "delta" => format!("delta{sbs} --paging=always"),
        "bat" => "bat -l diff --style=plain --paging=always".to_string(),
        _ => "less -R".to_string(),
    };
    let script = match src {
        DiffSource::Files(a, b) => {
            let (a, b) = (shell_quote(a), shell_quote(b));
            match viewer {
                "delta" => format!("delta{sbs} --paging=always {a} {b}"),
                _ => format!("diff -u {a} {b} | {pager}"),
            }
        }
        DiffSource::Patch(p) => {
            let p = shell_quote(p);
            match viewer {
                "delta" => format!("{pager} < {p}"),
                "bat" => format!("{pager} {p}"),
                _ => format!("less -R {p}"),
            }
        }
        DiffSource::Git(args) => {
            let args: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
            let args = args.join(" ");
            // Colour only when nothing downstream colours for us.
            let color = if viewer == "less" { "always" } else { "never" };
            let disp = shell_quote(&args.replace('\'', ""));
            format!(
                "d=$(git diff --color={color} {args}); if [ -z \"$d\" ]; then \
                 printf 'no changes for: git diff %s\\n\\nPress Enter to close.\\n' {disp}; \
                 read -r _; else printf '%s\\n' \"$d\" | {pager}; fi"
            )
        }
    };
    vec!["sh".into(), "-c".into(), script]
}

/// Turn the words after `diff` into a source, checking paths against
/// `cwd`: two existing files diff each other, one `.patch` / `.diff`
/// file is shown as is, `staged` / `cached` means the index, anything
/// else is passed to `git diff`.
pub fn source_from_args(args: &[String], cwd: &std::path::Path) -> DiffSource {
    let exists = |a: &str| cwd.join(a).is_file();
    match args {
        [] => DiffSource::Git(Vec::new()),
        [s] if s == "staged" || s == "cached" => DiffSource::Git(vec!["--cached".into()]),
        [p] if exists(p) && (p.ends_with(".patch") || p.ends_with(".diff")) => {
            DiffSource::Patch(p.clone())
        }
        [a, b] if exists(a) && exists(b) => DiffSource::Files(a.clone(), b.clone()),
        _ => DiffSource::Git(args.to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_from_words() {
        let dir = std::env::temp_dir().join(format!("pyre-diff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::fs::write(dir.join("b.txt"), "b").unwrap();
        std::fs::write(dir.join("x.patch"), "--- a\n+++ b\n").unwrap();
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(source_from_args(&s(&[]), &dir), DiffSource::Git(vec![]));
        assert_eq!(
            source_from_args(&s(&["staged"]), &dir),
            DiffSource::Git(vec!["--cached".into()])
        );
        assert_eq!(
            source_from_args(&s(&["a.txt", "b.txt"]), &dir),
            DiffSource::Files("a.txt".into(), "b.txt".into())
        );
        assert_eq!(
            source_from_args(&s(&["x.patch"]), &dir),
            DiffSource::Patch("x.patch".into())
        );
        assert_eq!(
            source_from_args(&s(&["HEAD~1", "--", "src"]), &dir),
            DiffSource::Git(s(&["HEAD~1", "--", "src"]))
        );
        let argv = viewer_argv(&DiffSource::Files("a b".into(), "c".into()), true);
        assert_eq!(argv[0], "sh");
        assert!(argv[2].contains("'a b'"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
