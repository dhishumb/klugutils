//! A small `.editorconfig` reader (no dependency): `root`, section globs
//! (`*`, `**`, `?`, `[abc]` / `[!abc]`, `{a,b}`, `{1..3}`), and the
//! properties kludge applies per buffer - `indent_style`, `indent_size`
//! (`tab` = the tab width), `tab_width`, `end_of_line`,
//! `insert_final_newline`, `trim_trailing_whitespace`. `charset` and
//! unknown keys are ignored.
//!
//! [`resolve`] walks up from the file's directory: nearer files win over
//! farther ones, later sections over earlier ones in one file, and a file
//! with `root = true` stops the walk. [`parse`] + [`Doc::apply`] are the
//! pure parts; `resolve` only reads files.

use std::path::{Path, PathBuf};

/// `end_of_line`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eol {
    Lf,
    CrLf,
    Cr,
}

/// What applies to one file. `None` = not set (kludge's own default).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Props {
    /// `indent_style = tab` (`Some(true)`) / `space` (`Some(false)`).
    pub indent_tabs: Option<bool>,
    /// `indent_size` in columns (`tab` resolves to the tab width).
    pub indent_size: Option<usize>,
    pub tab_width: Option<usize>,
    pub end_of_line: Option<Eol>,
    pub insert_final_newline: Option<bool>,
    pub trim_trailing_whitespace: Option<bool>,
}

impl Props {
    /// Nothing set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Props::default()
    }

    /// The indent unit: a tab, or `n` spaces. `None` when neither the
    /// style nor the size is set.
    #[must_use]
    pub fn indent_unit(&self) -> Option<String> {
        match (self.indent_tabs, self.indent_size) {
            (Some(true), _) => Some("\t".into()),
            (Some(false), Some(n)) | (None, Some(n)) => Some(" ".repeat(n.max(1))),
            (Some(false), None) => self.tab_width.map(|n| " ".repeat(n.max(1))),
            (None, None) => None,
        }
    }

    /// The tab width to render with: `tab_width`, else `indent_size`.
    #[must_use]
    pub fn render_tab_width(&self) -> Option<usize> {
        self.tab_width.or(self.indent_size).filter(|n| *n > 0)
    }

    /// Apply the save rules to `text`: trailing whitespace, the final
    /// newline, the line ending.
    #[must_use]
    pub fn apply_save_rules(&self, text: &str) -> String {
        let mut out = if self.trim_trailing_whitespace == Some(true) {
            trim_trailing(text)
        } else {
            text.to_string()
        };
        match self.insert_final_newline {
            Some(true) if !out.is_empty() && !out.ends_with('\n') => out.push('\n'),
            Some(false) => {
                while out.ends_with('\n') {
                    out.pop();
                    if out.ends_with('\r') {
                        out.pop();
                    }
                }
            }
            _ => {}
        }
        match self.end_of_line {
            Some(Eol::CrLf) => out.replace("\r\n", "\n").replace('\n', "\r\n"),
            Some(Eol::Cr) => out.replace("\r\n", "\n").replace('\n', "\r"),
            Some(Eol::Lf) => out.replace("\r\n", "\n"),
            None => out,
        }
    }
}

/// `text` with the whitespace at the end of every line removed.
#[must_use]
pub fn trim_trailing(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let cr = line.ends_with('\r');
        let body = line.trim_end_matches('\r').trim_end_matches([' ', '\t']);
        out.push_str(body);
        if cr {
            out.push('\r');
        }
    }
    out
}

/// One parsed `.editorconfig`.
#[derive(Clone, Debug, Default)]
pub struct Doc {
    pub root: bool,
    /// `(glob, [(key, value)])` in file order; keys lowercased.
    pub sections: Vec<(String, Vec<(String, String)>)>,
}

/// Parse an `.editorconfig` file's text.
#[must_use]
pub fn parse(text: &str) -> Doc {
    let mut doc = Doc::default();
    let mut current: Option<usize> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            doc.sections
                .push((line[1..line.len() - 1].trim().to_string(), Vec::new()));
            current = Some(doc.sections.len() - 1);
            continue;
        }
        let Some((k, v)) = line.split_once('=').or_else(|| line.split_once(':')) else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim().to_string();
        match current {
            None => {
                if key == "root" {
                    doc.root = val.eq_ignore_ascii_case("true");
                }
            }
            Some(i) => doc.sections[i].1.push((key, val)),
        }
    }
    doc
}

impl Doc {
    /// Apply this file's matching sections to `props` (later sections
    /// win). `rel` is the file's path relative to this file's directory,
    /// `/`-separated.
    pub fn apply(&self, rel: &str, props: &mut Props) {
        for (glob, kvs) in &self.sections {
            if !section_matches(glob, rel) {
                continue;
            }
            for (k, v) in kvs {
                set_prop(props, k, v);
            }
        }
    }
}

fn set_prop(p: &mut Props, k: &str, v: &str) {
    let lv = v.to_ascii_lowercase();
    let unset = lv == "unset";
    let flag = || match lv.as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    };
    match k {
        "indent_style" => {
            p.indent_tabs = match lv.as_str() {
                "tab" => Some(true),
                "space" => Some(false),
                _ => None,
            }
        }
        "indent_size" => {
            p.indent_size = if lv == "tab" {
                p.tab_width.or(p.indent_size)
            } else if unset {
                None
            } else {
                lv.parse().ok().filter(|n: &usize| *n > 0)
            }
        }
        "tab_width" => p.tab_width = lv.parse().ok().filter(|n: &usize| *n > 0),
        "end_of_line" => {
            p.end_of_line = match lv.as_str() {
                "lf" => Some(Eol::Lf),
                "crlf" => Some(Eol::CrLf),
                "cr" => Some(Eol::Cr),
                _ => None,
            }
        }
        "insert_final_newline" => p.insert_final_newline = flag(),
        "trim_trailing_whitespace" => p.trim_trailing_whitespace = flag(),
        _ => {}
    }
}

/// Whether a section header matches `rel` (editorconfig rules: a glob
/// with no `/` matches the file name at any depth; one with a `/` is
/// relative to the `.editorconfig`'s directory).
#[must_use]
pub fn section_matches(glob: &str, rel: &str) -> bool {
    let glob = glob.trim();
    if glob.contains('/') {
        let g = glob.strip_prefix('/').unwrap_or(glob);
        glob_match(g, rel)
    } else {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        glob_match(glob, name) || glob_match(&format!("**/{glob}"), rel)
    }
}

/// Expand `{a,b}` / `{1..3}` alternatives into plain globs.
fn expand_braces(glob: &str) -> Vec<String> {
    let chars: Vec<char> = glob.chars().collect();
    let mut depth = 0;
    let mut open = None;
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '\\' => {}
            '{' => {
                if depth == 0 {
                    open = Some(i);
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0
                    && let Some(o) = open
                {
                    let pre: String = chars[..o].iter().collect();
                    let body: String = chars[o + 1..i].iter().collect();
                    let post: String = chars[i + 1..].iter().collect();
                    let alts: Vec<String> = if let Some((a, b)) = body.split_once("..")
                        && let (Ok(a), Ok(b)) = (a.parse::<i64>(), b.parse::<i64>())
                    {
                        let (lo, hi) = (a.min(b), a.max(b));
                        (lo..=hi).map(|n| n.to_string()).collect()
                    } else if body.contains(',') {
                        split_top_commas(&body)
                    } else {
                        // `{single}` is literal.
                        vec![format!("{{{body}}}")]
                    };
                    let mut out = Vec::new();
                    for alt in alts {
                        for tail in expand_braces(&post) {
                            for full in expand_braces(&format!("{pre}{alt}")) {
                                out.push(format!("{full}{tail}"));
                            }
                        }
                    }
                    return out;
                }
            }
            _ => {}
        }
    }
    vec![glob.to_string()]
}

fn split_top_commas(s: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(String::new());
                continue;
            }
            _ => {}
        }
        out.last_mut().unwrap().push(c);
    }
    out
}

/// `glob` (with `{}` alternatives) against a `/`-separated path.
#[must_use]
pub fn glob_match(glob: &str, path: &str) -> bool {
    let p: Vec<char> = path.chars().collect();
    expand_braces(glob).iter().any(|g| {
        let g: Vec<char> = g.chars().collect();
        match_at(&g, &p)
    })
}

fn match_at(g: &[char], p: &[char]) -> bool {
    if g.is_empty() {
        return p.is_empty();
    }
    match g[0] {
        '*' if g.get(1) == Some(&'*') => {
            // `**` crosses `/`; `**/` also matches nothing.
            let rest = &g[2..];
            if rest.first() == Some(&'/') && match_at(&rest[1..], p) {
                return true;
            }
            (0..=p.len()).any(|i| match_at(rest, &p[i..]))
        }
        '*' => {
            let rest = &g[1..];
            let mut i = 0;
            loop {
                if match_at(rest, &p[i..]) {
                    return true;
                }
                if i >= p.len() || p[i] == '/' {
                    return false;
                }
                i += 1;
            }
        }
        '?' => !p.is_empty() && p[0] != '/' && match_at(&g[1..], &p[1..]),
        '[' => {
            let Some(end) = g.iter().position(|c| *c == ']').filter(|e| *e > 1) else {
                return !p.is_empty() && p[0] == '[' && match_at(&g[1..], &p[1..]);
            };
            if p.is_empty() {
                return false;
            }
            let mut set = &g[1..end];
            let neg = matches!(set.first(), Some('!' | '^'));
            if neg {
                set = &set[1..];
            }
            let mut hit = false;
            let mut i = 0;
            while i < set.len() {
                if i + 2 < set.len() && set[i + 1] == '-' {
                    if (set[i]..=set[i + 2]).contains(&p[0]) {
                        hit = true;
                    }
                    i += 3;
                } else {
                    if set[i] == p[0] {
                        hit = true;
                    }
                    i += 1;
                }
            }
            hit != neg && match_at(&g[end + 1..], &p[1..])
        }
        '\\' if g.len() > 1 => !p.is_empty() && p[0] == g[1] && match_at(&g[2..], &p[1..]),
        c => !p.is_empty() && p[0] == c && match_at(&g[1..], &p[1..]),
    }
}

/// The properties for `file`, from every `.editorconfig` from its
/// directory up to the first `root = true` (or the filesystem root).
#[must_use]
pub fn resolve(file: &Path) -> Props {
    let mut docs: Vec<(PathBuf, Doc)> = Vec::new();
    let mut dir = file.parent().map(Path::to_path_buf);
    while let Some(d) = dir {
        let cfg = d.join(".editorconfig");
        if let Ok(text) = std::fs::read_to_string(&cfg) {
            let doc = parse(&text);
            let root = doc.root;
            docs.push((d.clone(), doc));
            if root {
                break;
            }
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    let mut props = Props::default();
    // Farthest first, so nearer files override.
    for (d, doc) in docs.iter().rev() {
        let Ok(rel) = file.strip_prefix(d) else {
            continue;
        };
        let rel = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        doc.apply(&rel, &mut props);
    }
    props
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("*", "a.rs"));
        assert!(!glob_match("*", "src/a.rs"));
        assert!(glob_match("*.{rs,toml}", "Cargo.toml"));
        assert!(glob_match("**.rs", "src/x/a.rs"));
        assert!(glob_match("src/**/*.rs", "src/x/y/a.rs"));
        assert!(glob_match("src/**/*.rs", "src/a.rs"));
        assert!(glob_match("file?.txt", "file1.txt"));
        assert!(glob_match("[abc].py", "b.py"));
        assert!(!glob_match("[!abc].py", "b.py"));
        assert!(glob_match("v{1..3}.md", "v2.md"));
        assert!(!glob_match("v{1..3}.md", "v4.md"));
        assert!(glob_match("Makefile", "Makefile"));
        assert!(section_matches("*.py", "pkg/mod/a.py"));
        assert!(section_matches("lib/*.js", "lib/a.js"));
        assert!(!section_matches("lib/*.js", "x/lib/a.js"));
    }

    #[test]
    fn sections_apply_in_order() {
        let doc = parse(
            "root = true\n\n[*]\nindent_style = space\nindent_size = 4\ncharset = utf-8\n\
             trim_trailing_whitespace = true\n\n[*.go]\nindent_style = tab\n\n\
             [Makefile]\nindent_style = tab\ntab_width = 8\n# comment\n[*.md]\n\
             trim_trailing_whitespace = false\ninsert_final_newline = true\nend_of_line = crlf\n",
        );
        assert!(doc.root);
        let get = |rel: &str| {
            let mut p = Props::default();
            doc.apply(rel, &mut p);
            p
        };
        let rs = get("src/main.rs");
        assert_eq!(rs.indent_unit().as_deref(), Some("    "));
        assert_eq!(rs.trim_trailing_whitespace, Some(true));
        assert_eq!(get("cmd/x.go").indent_unit().as_deref(), Some("\t"));
        let mk = get("Makefile");
        assert_eq!(mk.render_tab_width(), Some(8));
        let md = get("README.md");
        assert_eq!(md.trim_trailing_whitespace, Some(false));
        assert_eq!(md.end_of_line, Some(Eol::CrLf));
        assert_eq!(md.apply_save_rules("a  \nb"), "a  \r\nb\r\n");
        assert_eq!(rs.apply_save_rules("x  \ny\t\n"), "x\ny\n");
    }

    #[test]
    fn indent_size_tab_and_final_newline_false() {
        let doc = parse("[*]\ntab_width = 3\nindent_size = tab\ninsert_final_newline = false\n");
        let mut p = Props::default();
        doc.apply("a.c", &mut p);
        assert_eq!(p.indent_size, Some(3));
        assert_eq!(p.apply_save_rules("x\n\n"), "x");
    }

    #[test]
    fn resolve_walks_up_and_stops_at_root() {
        let base = std::env::temp_dir().join(format!("kludge-ec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let sub = base.join("proj/src");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(base.join(".editorconfig"), "[*]\nindent_size = 8\n").unwrap();
        std::fs::write(
            base.join("proj/.editorconfig"),
            "root = true\n[*]\nindent_style = space\nindent_size = 2\n[src/*.rs]\nindent_size = 4\n",
        )
        .unwrap();
        std::fs::write(
            sub.join(".editorconfig"),
            "[*.rs]\ntrim_trailing_whitespace = true\n",
        )
        .unwrap();
        let p = resolve(&sub.join("a.rs"));
        assert_eq!(
            p.indent_unit().as_deref(),
            Some("    "),
            "nearer section wins"
        );
        assert_eq!(p.trim_trailing_whitespace, Some(true));
        let q = resolve(&base.join("proj/x.py"));
        assert_eq!(q.indent_size, Some(2), "root = true stops the walk (no 8)");
        let _ = std::fs::remove_dir_all(&base);
    }
}
