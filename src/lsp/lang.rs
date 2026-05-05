use std::path::{Path, PathBuf};

/// A language server bundle that maps to a file extension.
#[derive(Debug, Clone)]
pub struct ServerSpec {
    pub language_id: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    /// Files that mark a workspace root for this language, searched up from
    /// the file's directory.
    pub root_markers: &'static [&'static str],
}

/// Resolve the server for a file extension.
pub fn server_for_ext(ext: &str) -> Option<ServerSpec> {
    match ext {
        "rs" => Some(ServerSpec {
            language_id: "rust",
            program: "rust-analyzer",
            args: &[],
            root_markers: &["Cargo.toml", "rust-project.json", ".git"],
        }),
        "ts" | "tsx" => Some(ServerSpec {
            language_id: "typescript",
            program: "typescript-language-server",
            args: &["--stdio"],
            root_markers: &["package.json", "tsconfig.json", ".git"],
        }),
        "js" | "jsx" => Some(ServerSpec {
            language_id: "javascript",
            program: "typescript-language-server",
            args: &["--stdio"],
            root_markers: &["package.json", "jsconfig.json", ".git"],
        }),
        "py" => Some(ServerSpec {
            language_id: "python",
            program: "pyright-langserver",
            args: &["--stdio"],
            root_markers: &["pyproject.toml", "setup.py", "setup.cfg", ".git"],
        }),
        "go" => Some(ServerSpec {
            language_id: "go",
            program: "gopls",
            args: &[],
            root_markers: &["go.mod", ".git"],
        }),
        _ => None,
    }
}

/// Walk up from `start` looking for any of `markers`; fall back to start's
/// parent (or start itself if no parent).
pub fn workspace_root(start: &Path, markers: &[&str]) -> PathBuf {
    let from = if start.is_file() {
        start.parent().unwrap_or(start)
    } else {
        start
    };
    for ancestor in from.ancestors() {
        for m in markers {
            if ancestor.join(m).exists() {
                return ancestor.to_path_buf();
            }
        }
    }
    from.to_path_buf()
}
