//! Include filters for the workspace search modal: query tokens
//! (`t:py`, `g:services/a/**`, `!g:*_test.py`, `in:src/`) and the `F7`
//! filter form, compiled into one [`PathFilter`] that every mode applies
//! to root-relative paths.
//!
//! The form's [`FilterSpec`] is remembered per session; a query's tokens
//! override it field by field (a `t:` token replaces the form's types,
//! and so on), so a one-off query never has to clear the form first.

use std::{
    collections::HashMap,
    path::Path,
    process::{Command, Stdio},
    sync::OnceLock,
};

use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};

/// One set of include filters: what the form holds, or what a query's
/// tokens say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterSpec {
    /// File types (`py`, `rs`, ...): a path matches any of them.
    pub types: Vec<String>,
    /// Include globs (`g:`): a path matches any of them.
    pub include: Vec<String>,
    /// Exclude globs (`!g:`): a path matching any is dropped.
    pub exclude: Vec<String>,
    /// Path prefix (`in:`), root-relative.
    pub prefix: String,
}

impl FilterSpec {
    /// Nothing filtered.
    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
            && self.include.is_empty()
            && self.exclude.is_empty()
            && self.prefix.is_empty()
    }

    /// `self` (the form) with every field `over` (the query's tokens)
    /// sets replaced by `over`'s.
    pub fn overlay(&self, over: &FilterSpec) -> FilterSpec {
        let pick =
            |a: &Vec<String>, b: &Vec<String>| if b.is_empty() { a.clone() } else { b.clone() };
        FilterSpec {
            types: pick(&self.types, &over.types),
            include: pick(&self.include, &over.include),
            exclude: pick(&self.exclude, &over.exclude),
            prefix: if over.prefix.is_empty() {
                self.prefix.clone()
            } else {
                over.prefix.clone()
            },
        }
    }

    /// The filter as header chips, in token syntax.
    pub fn chips(&self) -> Vec<String> {
        let mut out: Vec<String> = self.types.iter().map(|t| format!("t:{t}")).collect();
        out.extend(self.include.iter().map(|g| format!("g:{g}")));
        out.extend(self.exclude.iter().map(|g| format!("!g:{g}")));
        if !self.prefix.is_empty() {
            out.push(format!("in:{}", self.prefix));
        }
        out
    }

    /// A stable key for caches: equal specs give equal keys.
    pub fn signature(&self) -> String {
        self.chips().join(" ")
    }

    /// The form's four fields, as text (lists space-separated).
    pub fn form_values(&self) -> [String; 4] {
        [
            self.types.join(" "),
            self.include.join(" "),
            self.exclude.join(" "),
            self.prefix.clone(),
        ]
    }

    /// Parse the form's four fields back (lists split on spaces / commas).
    pub fn from_form(types: &str, include: &str, exclude: &str, prefix: &str) -> FilterSpec {
        let list = |s: &str| -> Vec<String> {
            s.split([' ', ','])
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .collect()
        };
        FilterSpec {
            types: list(types),
            include: list(include),
            exclude: list(exclude),
            prefix: prefix.trim().to_string(),
        }
    }
}

/// A query split into the text the backend searches for and its filter
/// tokens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedQuery {
    /// The query with every token removed (unchanged when it has none).
    pub text: String,
    pub tokens: FilterSpec,
}

/// Pull `t:` / `g:` / `!g:` / `in:` tokens (whitespace-separated words)
/// out of `query`. A token with no value yet (`t:` mid-typing) is dropped
/// without filtering anything.
pub fn parse_query(query: &str) -> ParsedQuery {
    let mut tokens = FilterSpec::default();
    let mut words = Vec::new();
    let mut any = false;
    for w in query.split_whitespace() {
        let tok = if let Some(v) = w.strip_prefix("!g:") {
            Some((&mut tokens.exclude, v))
        } else if let Some(v) = w.strip_prefix("g:") {
            Some((&mut tokens.include, v))
        } else if let Some(v) = w.strip_prefix("t:") {
            Some((&mut tokens.types, v))
        } else if let Some(v) = w.strip_prefix("in:") {
            any = true;
            if !v.is_empty() {
                tokens.prefix = v.to_string();
            }
            None
        } else {
            words.push(w);
            None
        };
        if let Some((list, v)) = tok {
            any = true;
            if !v.is_empty() {
                list.push(v.to_string());
            }
        }
    }
    let text = if any {
        words.join(" ")
    } else {
        query.to_string()
    };
    ParsedQuery { text, tokens }
}

/// Globs per file type, as `rg --type-list` reports them — filled once,
/// on a worker ([`prewarm_types`]); until then (or without `rg`) the
/// [`builtin_types`] map answers.
static RG_TYPES: OnceLock<Option<HashMap<String, Vec<String>>>> = OnceLock::new();

/// Probe `rg --type-list` once per process. Spawns a process: call it
/// from a worker thread.
pub fn prewarm_types() {
    RG_TYPES.get_or_init(|| {
        let out = Command::new("rg")
            .arg("--type-list")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| parse_type_list(&String::from_utf8_lossy(&out.stdout)))
    });
}

/// Parse `rg --type-list` (`name: glob, glob` per line).
pub fn parse_type_list(s: &str) -> HashMap<String, Vec<String>> {
    s.lines()
        .filter_map(|l| {
            let (name, globs) = l.split_once(':')?;
            let globs: Vec<String> = globs
                .split(',')
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .map(str::to_string)
                .collect();
            Some((name.trim().to_string(), globs))
        })
        .collect()
}

/// The built-in type map, used when `rg` is missing (or not probed yet).
pub fn builtin_types() -> &'static [(&'static str, &'static [&'static str])] {
    &[
        ("c", &["*.c", "*.h"]),
        (
            "cpp",
            &["*.cpp", "*.cc", "*.cxx", "*.hpp", "*.hh", "*.hxx", "*.h"],
        ),
        ("cs", &["*.cs"]),
        ("css", &["*.css", "*.scss"]),
        ("dart", &["*.dart"]),
        ("docker", &["Dockerfile", "*.dockerfile", "Dockerfile.*"]),
        ("elixir", &["*.ex", "*.exs"]),
        ("go", &["*.go"]),
        ("haskell", &["*.hs", "*.lhs"]),
        ("html", &["*.html", "*.htm"]),
        ("java", &["*.java"]),
        ("js", &["*.js", "*.mjs", "*.cjs", "*.jsx"]),
        ("json", &["*.json"]),
        ("kotlin", &["*.kt", "*.kts"]),
        ("lua", &["*.lua"]),
        ("make", &["Makefile", "makefile", "GNUmakefile", "*.mk"]),
        ("md", &["*.md", "*.markdown"]),
        ("markdown", &["*.md", "*.markdown"]),
        ("php", &["*.php"]),
        ("proto", &["*.proto"]),
        ("py", &["*.py", "*.pyi"]),
        ("rb", &["*.rb", "Gemfile", "*.gemspec"]),
        ("ruby", &["*.rb", "Gemfile", "*.gemspec"]),
        ("rust", &["*.rs"]),
        ("rs", &["*.rs"]),
        ("scala", &["*.scala", "*.sc"]),
        ("sh", &["*.sh", "*.bash", "*.zsh"]),
        ("sql", &["*.sql"]),
        ("swift", &["*.swift"]),
        ("terraform", &["*.tf", "*.tfvars"]),
        ("tf", &["*.tf", "*.tfvars"]),
        ("toml", &["*.toml"]),
        ("ts", &["*.ts", "*.tsx", "*.mts", "*.cts"]),
        ("yaml", &["*.yaml", "*.yml"]),
        ("zig", &["*.zig"]),
    ]
}

/// The globs for type `name`: `rg`'s when it was probed, else built-in.
/// `rs` is an alias for rg's `rust`.
pub fn type_globs(name: &str) -> Option<Vec<String>> {
    if let Some(Some(m)) = RG_TYPES.get() {
        let key = if name == "rs" && !m.contains_key("rs") {
            "rust"
        } else {
            name
        };
        if let Some(g) = m.get(key) {
            return Some(g.clone());
        }
    }
    builtin_types()
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, g)| g.iter().map(|s| s.to_string()).collect())
}

/// Globs split by what they are matched against: a glob with a `/` sees
/// the whole root-relative path (`**` crosses directories, `*` doesn't),
/// one without sees only the file name — as in `.gitignore` / `rg -g`.
#[derive(Debug)]
struct Globs {
    full: GlobSet,
    base: GlobSet,
}

impl Globs {
    fn build(patterns: &[String]) -> Option<Globs> {
        let mut full = GlobSetBuilder::new();
        let mut base = GlobSetBuilder::new();
        let mut any = false;
        for p in patterns {
            let p = p.trim().trim_start_matches("./");
            if p.is_empty() {
                continue;
            }
            let anchored = p.contains('/');
            let mut p = p.trim_start_matches('/').to_string();
            if p.ends_with('/') {
                p.push_str("**");
            }
            let glob = if anchored {
                GlobBuilder::new(&p).literal_separator(true).build()
            } else {
                Glob::new(&p)
            };
            if let Ok(g) = glob {
                any = true;
                if anchored {
                    full.add(g);
                } else {
                    base.add(g);
                }
            }
        }
        if !any {
            return None;
        }
        Some(Globs {
            full: full.build().ok()?,
            base: base.build().ok()?,
        })
    }

    fn is_match(&self, rel: &str) -> bool {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        self.full.is_match(rel) || self.base.is_match(name)
    }
}

/// A compiled [`FilterSpec`]. `matches` takes a root-relative,
/// `/`-separated path.
#[derive(Debug, Default)]
pub struct PathFilter {
    types: Option<Globs>,
    /// Some types were asked for but none is known: nothing matches.
    types_unknown_only: bool,
    /// Type names no map knows (shown as `t:name?` chips).
    pub unknown_types: Vec<String>,
    include: Option<Globs>,
    exclude: Option<Globs>,
    prefix: String,
}

impl PathFilter {
    /// Compile `spec`.
    pub fn new(spec: &FilterSpec) -> PathFilter {
        let mut type_globs_all = Vec::new();
        let mut unknown = Vec::new();
        for t in &spec.types {
            match type_globs(t) {
                Some(g) => type_globs_all.extend(g),
                None => unknown.push(t.clone()),
            }
        }
        let types = Globs::build(&type_globs_all);
        let prefix = spec
            .prefix
            .trim()
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_string();
        PathFilter {
            types_unknown_only: !spec.types.is_empty() && types.is_none(),
            types,
            unknown_types: unknown,
            include: Globs::build(&spec.include),
            exclude: Globs::build(&spec.exclude),
            prefix,
        }
    }

    /// Whether every path passes.
    pub fn is_empty(&self) -> bool {
        self.types.is_none()
            && !self.types_unknown_only
            && self.include.is_none()
            && self.exclude.is_none()
            && self.prefix.is_empty()
    }

    /// Whether the root-relative `rel` passes every filter.
    pub fn matches(&self, rel: &str) -> bool {
        if self.types_unknown_only {
            return false;
        }
        if !self.prefix.is_empty() {
            let p = self.prefix.trim_end_matches('/');
            let under = rel == p || rel.strip_prefix(p).is_some_and(|r| r.starts_with('/'));
            if !under {
                return false;
            }
        }
        if let Some(t) = &self.types
            && !t.is_match(rel)
        {
            return false;
        }
        if let Some(i) = &self.include
            && !i.is_match(rel)
        {
            return false;
        }
        if let Some(x) = &self.exclude
            && x.is_match(rel)
        {
            return false;
        }
        true
    }

    /// [`PathFilter::matches`] for an absolute `path` under `root`;
    /// a path outside `root` never matches.
    pub fn matches_abs(&self, root: &Path, path: &Path) -> bool {
        if self.is_empty() {
            return true;
        }
        match path.strip_prefix(root) {
            Ok(rel) => self.matches(&rel_string(rel)),
            Err(_) => false,
        }
    }
}

/// A relative path as a `/`-separated string.
pub fn rel_string(rel: &Path) -> String {
    let s = rel.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '/' {
        s.into_owned()
    } else {
        s.replace(std::path::MAIN_SEPARATOR, "/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_parsed_out_of_the_query() {
        let p = parse_query("charge t:py g:services/billing/** !g:*_test.py in:src/ card");
        assert_eq!(p.text, "charge card");
        assert_eq!(p.tokens.types, vec!["py"]);
        assert_eq!(p.tokens.include, vec!["services/billing/**"]);
        assert_eq!(p.tokens.exclude, vec!["*_test.py"]);
        assert_eq!(p.tokens.prefix, "src/");
        // Repeatable.
        let p = parse_query("g:a/** g:b/** x");
        assert_eq!(p.tokens.include, vec!["a/**", "b/**"]);
        // No tokens: the text is untouched (a regex keeps its spaces).
        assert_eq!(parse_query("a  b").text, "a  b");
        // Half-typed: dropped, filters nothing.
        let p = parse_query("foo t:");
        assert_eq!(p.text, "foo");
        assert!(p.tokens.is_empty());
    }

    #[test]
    fn tokens_override_the_form_field_by_field() {
        let form = FilterSpec::from_form("rs", "crates/**", "", "src");
        let toks = parse_query("t:py x").tokens;
        let eff = form.overlay(&toks);
        assert_eq!(eff.types, vec!["py"]);
        assert_eq!(eff.include, vec!["crates/**"]);
        assert_eq!(eff.prefix, "src");
        assert_eq!(eff.chips(), vec!["t:py", "g:crates/**", "in:src"]);
        assert_eq!(
            FilterSpec::from_form("py, rs", "", "", "").types,
            vec!["py", "rs"]
        );
    }

    #[test]
    fn the_compiled_filter_matches_types_globs_and_prefixes() {
        let f = |q: &str| PathFilter::new(&parse_query(q).tokens);
        let py = f("t:py");
        assert!(py.matches("services/a/app.py"));
        assert!(!py.matches("services/a/lib.rs"));
        assert!(f("t:rs").matches("services/b/lib.rs"));
        let a = f("g:services/a/**");
        assert!(a.matches("services/a/x/app.py"));
        assert!(!a.matches("services/b/app.py"));
        // `*` doesn't cross a directory in an anchored glob.
        assert!(!f("g:services/*.py").matches("services/a/app.py"));
        let no_tests = f("!g:*_test.py");
        assert!(no_tests.matches("services/a/app.py"));
        assert!(!no_tests.matches("services/a/app_test.py"));
        let src = f("in:src/");
        assert!(src.matches("src/main.rs"));
        assert!(!src.matches("srcx/main.rs"));
        assert!(!src.matches("lib/src/main.rs"));
        // An unknown type matches nothing, and says so.
        let bad = f("t:nosuchlang");
        assert!(!bad.matches("a.py"));
        assert_eq!(bad.unknown_types, vec!["nosuchlang"]);
        assert!(f("").is_empty());
    }

    #[test]
    fn rg_type_lists_parse_and_the_builtin_map_covers_thirty_languages() {
        let m = parse_type_list("py: *.py, *.pyi\nrust: *.rs\n");
        assert_eq!(m["py"], vec!["*.py", "*.pyi"]);
        assert_eq!(m["rust"], vec!["*.rs"]);
        assert!(builtin_types().len() >= 30);
        assert!(type_globs("rs").unwrap().contains(&"*.rs".to_string()));
    }
}
