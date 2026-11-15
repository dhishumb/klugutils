//! Comment toggling (`gcc`, `gc{motion}`, visual `gc`).
//!
//! The comment syntax comes from a table keyed by the syntect scope of the
//! buffer's grammar (`source.rust` -> `//`), then the file's extension,
//! then its whole name for files without one (`Jenkinsfile`,
//! `Dockerfile`, `.env.local`). HTML / XML / Markdown and CSS have no line
//! comment, so each line is wrapped in a block pair instead.
//!
//! Toggle rule: if every non-blank line in the range is commented, all of
//! them are uncommented; otherwise every non-blank line is commented at
//! the range's minimum indent (so the block keeps its shape). Blank lines
//! are left alone.

/// How a language comments one line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentStyle {
    /// A line-comment leader (`//`, `#`, `--`, `;`, `%`).
    Line(&'static str),
    /// A block pair wrapped around each line (`<!--` `-->`, `/*` `*/`).
    Block(&'static str, &'static str),
}

/// Scope prefixes, most specific first.
const BY_SCOPE: &[(&str, CommentStyle)] = &[
    ("text.html.markdown", CommentStyle::Block("<!--", "-->")),
    ("text.html", CommentStyle::Block("<!--", "-->")),
    ("text.xml", CommentStyle::Block("<!--", "-->")),
    ("source.css", CommentStyle::Block("/*", "*/")),
    ("source.scss", CommentStyle::Line("//")),
    ("source.sass", CommentStyle::Line("//")),
    ("source.less", CommentStyle::Line("//")),
    ("source.rust", CommentStyle::Line("//")),
    ("source.c", CommentStyle::Line("//")),
    // `source.c++` is not under `source.c` (no `.` after the `c`).
    ("source.c++", CommentStyle::Line("//")),
    ("source.objc", CommentStyle::Line("//")),
    ("source.objc++", CommentStyle::Line("//")),
    ("source.groovy", CommentStyle::Line("//")),
    ("source.php", CommentStyle::Line("//")),
    ("embedding.php", CommentStyle::Line("//")),
    ("source.cs", CommentStyle::Line("//")),
    ("source.js", CommentStyle::Line("//")),
    ("source.ts", CommentStyle::Line("//")),
    ("source.tsx", CommentStyle::Line("//")),
    ("source.go", CommentStyle::Line("//")),
    ("source.java", CommentStyle::Line("//")),
    ("source.kotlin", CommentStyle::Line("//")),
    ("source.swift", CommentStyle::Line("//")),
    ("source.scala", CommentStyle::Line("//")),
    ("source.dart", CommentStyle::Line("//")),
    ("source.zig", CommentStyle::Line("//")),
    ("source.proto", CommentStyle::Line("//")),
    // Strict JSON has no comments, but the JSON files people edit by hand
    // (`launch.json`, `settings.json`, `tsconfig.json`) are JSONC, and VS
    // Code's toggle uses `//` in every `.json`.
    ("source.json", CommentStyle::Line("//")),
    ("source.python", CommentStyle::Line("#")),
    ("source.shell", CommentStyle::Line("#")),
    ("source.fish", CommentStyle::Line("#")),
    ("source.toml", CommentStyle::Line("#")),
    ("source.yaml", CommentStyle::Line("#")),
    ("source.ruby", CommentStyle::Line("#")),
    ("source.perl", CommentStyle::Line("#")),
    ("source.r", CommentStyle::Line("#")),
    ("source.elixir", CommentStyle::Line("#")),
    ("source.makefile", CommentStyle::Line("#")),
    ("source.dockerfile", CommentStyle::Line("#")),
    ("source.nix", CommentStyle::Line("#")),
    ("source.terraform", CommentStyle::Line("#")),
    ("source.hcl", CommentStyle::Line("#")),
    ("source.git", CommentStyle::Line("#")),
    ("text.git", CommentStyle::Line("#")),
    ("source.env", CommentStyle::Line("#")),
    ("source.graphql", CommentStyle::Line("#")),
    ("source.julia", CommentStyle::Line("#")),
    ("source.powershell", CommentStyle::Line("#")),
    ("source.cmake", CommentStyle::Line("#")),
    ("source.nginx", CommentStyle::Line("#")),
    ("source.java-props", CommentStyle::Line("#")),
    ("source.lua", CommentStyle::Line("--")),
    ("source.sql", CommentStyle::Line("--")),
    ("source.haskell", CommentStyle::Line("--")),
    ("source.elm", CommentStyle::Line("--")),
    ("source.lisp", CommentStyle::Line(";")),
    ("source.clojure", CommentStyle::Line(";")),
    ("source.scheme", CommentStyle::Line(";")),
    ("source.ini", CommentStyle::Line(";")),
    ("source.asm", CommentStyle::Line(";")),
    ("text.tex", CommentStyle::Line("%")),
    ("source.erlang", CommentStyle::Line("%")),
    ("source.matlab", CommentStyle::Line("%")),
    ("source.vim", CommentStyle::Line("\"")),
];

/// The comment style for a syntect scope (`source.rust`), if known. Case
/// does not matter (Kotlin's grammar says `source.Kotlin`).
#[must_use]
pub fn style_for_scope(scope: &str) -> Option<CommentStyle> {
    let scope = scope.to_ascii_lowercase();
    BY_SCOPE
        .iter()
        .find(|(p, _)| {
            scope
                .strip_prefix(p)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
        .map(|(_, s)| *s)
}

/// The comment style for a file extension, for files no grammar claims.
#[must_use]
pub fn style_for_ext(ext: &str) -> Option<CommentStyle> {
    Some(match ext {
        "rs" | "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "hh" | "cs" | "js" | "jsx" | "ts"
        | "tsx" | "mjs" | "cjs" | "mts" | "cts" | "go" | "java" | "kt" | "kts" | "swift"
        | "scala" | "dart" | "zig" | "proto" | "scss" | "jsonc" | "json5" | "groovy" | "gradle"
        | "gvy" | "jenkinsfile" | "php" => CommentStyle::Line("//"),
        "py" | "pyi" | "sh" | "bash" | "zsh" | "fish" | "toml" | "yaml" | "yml" | "rb" | "pl"
        | "r" | "ex" | "exs" | "mk" | "nix" | "tf" | "hcl" | "conf" | "env" | "gitignore"
        | "dockerignore" | "properties" | "cfg" | "ps1" | "psm1" | "cmake" | "jl"
        | "dockerfile" | "graphql" | "gql" => CommentStyle::Line("#"),
        "lua" | "sql" | "hs" | "elm" => CommentStyle::Line("--"),
        "lisp" | "el" | "clj" | "scm" | "ini" | "asm" => CommentStyle::Line(";"),
        "tex" | "erl" | "m" => CommentStyle::Line("%"),
        "vim" => CommentStyle::Line("\""),
        "html" | "htm" | "xml" | "svg" | "md" | "markdown" | "vue" => {
            CommentStyle::Block("<!--", "-->")
        }
        "css" => CommentStyle::Block("/*", "*/"),
        _ => return None,
    })
}

/// The style a buffer with extension `ext` (and its resolved grammar's
/// scope, when there is one) uses. Scope first, extension second.
#[must_use]
pub fn style_for(scope: Option<&str>, ext: Option<&str>) -> Option<CommentStyle> {
    scope
        .and_then(style_for_scope)
        .or_else(|| ext.and_then(style_for_ext))
}

/// The comment style for a whole file name, for files whose name says the
/// language (`Jenkinsfile`, `Dockerfile.dev`, `Makefile`, `.env.local`).
#[must_use]
pub fn style_for_name(name: &str) -> Option<CommentStyle> {
    let hash = CommentStyle::Line("#");
    let starts = |p: &str| name == p || name.starts_with(&format!("{p}."));
    if starts("Jenkinsfile") {
        return Some(CommentStyle::Line("//"));
    }
    if ["Dockerfile", "Containerfile", ".env"]
        .into_iter()
        .any(starts)
    {
        return Some(hash);
    }
    matches!(
        name,
        "Makefile"
            | "makefile"
            | "GNUmakefile"
            | "CMakeLists.txt"
            | ".gitignore"
            | ".dockerignore"
            | ".gitattributes"
            | ".bashrc"
            | ".bash_profile"
            | ".zshrc"
            | ".zprofile"
            | ".zshenv"
            | ".profile"
            | ".editorconfig"
            | "Vagrantfile"
            | "Gemfile"
            | "Rakefile"
            | "Procfile"
    )
    .then_some(hash)
}

/// The style for a file: its grammar's scope, then `path`'s extension,
/// then its whole name ([`style_for_name`]).
#[must_use]
pub fn style_for_path(scope: Option<&str>, path: &std::path::Path) -> Option<CommentStyle> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    style_for(scope, ext.as_deref()).or_else(|| {
        path.file_name()
            .and_then(|n| n.to_str())
            .and_then(style_for_name)
    })
}

fn indent_len(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

fn split_at_char(line: &str, n: usize) -> (&str, &str) {
    let b = line.char_indices().nth(n).map_or(line.len(), |(i, _)| i);
    line.split_at(b)
}

/// Whether `line` (non-blank) is commented in `style`.
#[must_use]
pub fn is_commented(line: &str, style: CommentStyle) -> bool {
    let t = line.trim_start();
    match style {
        CommentStyle::Line(l) => t.starts_with(l),
        CommentStyle::Block(o, c) => t.starts_with(o) && t.trim_end().ends_with(c),
    }
}

fn uncomment(line: &str, style: CommentStyle) -> String {
    let n = indent_len(line);
    let (ind, rest) = split_at_char(line, n);
    match style {
        CommentStyle::Line(l) => {
            let r = rest.strip_prefix(l).unwrap_or(rest);
            let r = r.strip_prefix(' ').unwrap_or(r);
            format!("{ind}{r}")
        }
        CommentStyle::Block(o, c) => {
            let r = rest.trim_end();
            let r = r.strip_prefix(o).unwrap_or(r);
            let r = r.strip_suffix(c).unwrap_or(r);
            let r = r.strip_prefix(' ').unwrap_or(r);
            let r = r.strip_suffix(' ').unwrap_or(r);
            format!("{ind}{r}")
        }
    }
}

fn comment(line: &str, at: usize, style: CommentStyle) -> String {
    let (ind, rest) = split_at_char(line, at);
    match style {
        CommentStyle::Line(l) => format!("{ind}{l} {rest}"),
        CommentStyle::Block(o, c) => format!("{ind}{o} {rest} {c}"),
    }
}

/// Toggle comments over `lines` in place (see the module doc). Returns
/// whether anything changed.
pub fn toggle(lines: &mut [String], style: CommentStyle) -> bool {
    let non_blank: Vec<usize> = (0..lines.len())
        .filter(|&i| !lines[i].trim().is_empty())
        .collect();
    if non_blank.is_empty() {
        return false;
    }
    let all = non_blank.iter().all(|&i| is_commented(&lines[i], style));
    if all {
        for &i in &non_blank {
            lines[i] = uncomment(&lines[i], style);
        }
    } else {
        let at = non_blank
            .iter()
            .map(|&i| indent_len(&lines[i]))
            .min()
            .unwrap_or(0);
        for &i in &non_blank {
            lines[i] = comment(&lines[i], at, style);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, style: CommentStyle) -> String {
        let mut v: Vec<String> = text.split('\n').map(String::from).collect();
        toggle(&mut v, style);
        v.join("\n")
    }

    #[test]
    fn line_comments_keep_the_block_shape_and_round_trip() {
        let s = CommentStyle::Line("//");
        let src = "    let a = 1;\n\n        b();";
        let on = run(src, s);
        assert_eq!(on, "    // let a = 1;\n\n    //     b();");
        assert_eq!(run(&on, s), src);
    }

    #[test]
    fn a_mixed_range_comments_everything() {
        let s = CommentStyle::Line("#");
        assert_eq!(run("# a\nb", s), "# # a\n# b");
        assert_eq!(
            run("# a\n#b", s),
            "a\nb",
            "uncomment drops one space when present"
        );
    }

    #[test]
    fn block_styles_wrap_each_line() {
        let s = CommentStyle::Block("<!--", "-->");
        let on = run("  <p>x</p>", s);
        assert_eq!(on, "  <!-- <p>x</p> -->");
        assert_eq!(run(&on, s), "  <p>x</p>");
    }

    #[test]
    fn styles_by_scope_and_ext() {
        assert_eq!(
            style_for_scope("source.rust"),
            Some(CommentStyle::Line("//"))
        );
        assert_eq!(
            style_for_scope("source.shell.bash"),
            Some(CommentStyle::Line("#"))
        );
        assert_eq!(
            style_for_scope("source.lua"),
            Some(CommentStyle::Line("--"))
        );
        assert_eq!(style_for(None, Some("toml")), Some(CommentStyle::Line("#")));
        assert_eq!(
            style_for(None, Some("html")),
            Some(CommentStyle::Block("<!--", "-->"))
        );
        assert_eq!(style_for(None, Some("zzz")), None);
    }

    const SLASH: Option<CommentStyle> = Some(CommentStyle::Line("//"));
    const HASH: Option<CommentStyle> = Some(CommentStyle::Line("#"));
    const DASH: Option<CommentStyle> = Some(CommentStyle::Line("--"));
    const SEMI: Option<CommentStyle> = Some(CommentStyle::Line(";"));

    #[test]
    fn the_added_scopes() {
        for (scope, want) in [
            ("source.python", HASH),
            ("source.shell.bash", HASH),
            ("source.toml", HASH),
            ("source.yaml", HASH),
            ("source.groovy", SLASH),
            ("source.ruby", HASH),
            ("source.perl", HASH),
            ("source.makefile", HASH),
            ("source.dockerfile", HASH),
            ("source.ini", SEMI),
            ("source.sql", DASH),
            ("source.lua", DASH),
            ("source.graphql", HASH),
            ("source.r", HASH),
            ("source.julia", HASH),
            ("source.powershell", HASH),
            ("source.cmake", HASH),
            ("source.env", HASH),
            ("text.git.ignore", HASH),
            ("source.java-props", HASH),
            ("source.c++", SLASH),
            ("source.Kotlin", SLASH),
            ("embedding.php", SLASH),
        ] {
            assert_eq!(style_for_scope(scope), want, "{scope}");
        }
        // A prefix only matches at a `.`: `source.js` is not `source.json`'s.
        assert_eq!(style_for_scope("source.rubyx"), None);
        assert_eq!(style_for_scope("source.cx"), None);
    }

    #[test]
    fn the_added_extensions() {
        for ext in [
            "groovy",
            "gradle",
            "gvy",
            "jenkinsfile",
            "kts",
            "json5",
            "cjs",
        ] {
            assert_eq!(style_for_ext(ext), SLASH, "{ext}");
        }
        for ext in [
            "properties",
            "cfg",
            "ps1",
            "cmake",
            "jl",
            "dockerfile",
            "graphql",
            "gql",
        ] {
            assert_eq!(style_for_ext(ext), HASH, "{ext}");
        }
    }

    #[test]
    fn files_named_for_their_language() {
        use std::path::Path;
        for (name, want) in [
            ("Jenkinsfile", SLASH),
            ("Jenkinsfile.release", SLASH),
            ("Dockerfile", HASH),
            ("Dockerfile.dev", HASH),
            ("Containerfile", HASH),
            ("Makefile", HASH),
            ("GNUmakefile", HASH),
            (".env", HASH),
            (".env.local", HASH),
            (".gitignore", HASH),
            (".bashrc", HASH),
            (".zshrc", HASH),
            (".profile", HASH),
            ("README", None),
            ("foo.zzz", None),
        ] {
            assert_eq!(style_for_path(None, Path::new(name)), want, "{name}");
            let nested = Path::new("/w/repo/ci").join(name);
            assert_eq!(style_for_path(None, &nested), want, "{nested:?}");
        }
        // The grammar's scope still wins; the extension before the name.
        assert_eq!(
            style_for_path(Some("source.rust"), Path::new("Makefile")),
            SLASH
        );
        assert_eq!(style_for_path(None, Path::new("x/Build.GRADLE")), SLASH);
    }

    /// The owner's file types through the real grammars, the way a
    /// buffer resolves them (`syntax::syntax_for`), then this table.
    #[test]
    fn every_daily_file_type_has_a_style() {
        use std::path::Path;
        for (name, want) in [
            ("a.py", HASH),
            ("a.js", SLASH),
            ("a.mjs", SLASH),
            ("a.cjs", SLASH),
            ("a.ts", SLASH),
            ("a.tsx", SLASH),
            ("a.json", SLASH),
            ("a.rs", SLASH),
            ("a.sh", HASH),
            (".bashrc", HASH),
            ("a.yaml", HASH),
            ("a.yml", HASH),
            ("a.toml", HASH),
            ("a.groovy", SLASH),
            ("build.gradle", SLASH),
            ("Jenkinsfile", SLASH),
            ("Dockerfile", HASH),
            ("Containerfile", HASH),
            ("Makefile", HASH),
            (".env", HASH),
            (".gitignore", HASH),
            ("a.ps1", HASH),
            ("CMakeLists.txt", HASH),
            ("a.kts", SLASH),
            ("a.cpp", SLASH),
            ("a.hpp", SLASH),
            ("a.properties", HASH),
            ("a.sql", DASH),
        ] {
            let p = Path::new(name);
            let scope = crate::syntax::syntax_for(p, "").map(|s| s.scope.to_string());
            assert_eq!(
                style_for_path(scope.as_deref(), p),
                want,
                "{name} ({scope:?})"
            );
        }
    }
}
