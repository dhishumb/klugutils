//! Project + user rules layer (Phase B of the coder plan).
//!
//! Two sources, both optional:
//! - the `rules` config document (or the `$KLUDGE_RULES_PATH` file) —
//!   user defaults, handed in as text by the config store's owner.
//! - `<repo>/.kludge/rules.toml` — per-project file, walked up from cwd.
//!
//! Project wins on conflicts. Free-form text rules become a system
//! prompt block; `[[lints]]` entries fire as advisory annotations
//! against generated code (regex-based for v1; AST-based later).
//!
//! Per the coder plan: enforcement is **advisory** — the loop never
//! aborts on lint findings; the user re-prompts based on observation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobSet, GlobSetBuilder};
use kludge_tab_api::SessionCtx;
use regex::Regex;
use serde::Deserialize;

/// Fully merged rules state. Cheap to hand around (small).
#[derive(Default, Debug, Clone)]
pub struct Rules {
    /// Section name → lines of free-form rules. Section names follow
    /// the source TOML — `[code.style]` becomes `"code.style"`,
    /// `[agent_use]` becomes `"agent_use"`, etc.
    pub sections: BTreeMap<String, Vec<String>>,
    pub lints: Vec<LintRule>,
    /// Where rules were loaded from (a document label or a file path).
    /// Surfaced by `!rules`.
    pub sources: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct LintRule {
    pub name: String,
    pub message: String,
    pub severity: Severity,
    pub paths: GlobSet,
    pub exclude: GlobSet,
    pub deny: Option<Regex>,
    pub require: Option<Regex>,
    pub preceding: Option<Regex>,
    /// Built-in AST checker. When set, `lint_file` parses the file
    /// with the appropriate parser (`syn` for Rust today; tree-sitter
    /// queued for other languages) and runs the checker instead of
    /// the regex pair. Regex and AST are mutually exclusive on the
    /// same rule — the loader rejects a lint that declares both.
    pub ast: Option<AstCheck>,
}

/// Built-in AST checks the lint engine understands. Tree-sitter
/// queries are queued — add new Rust-only checks alongside
/// `RustUnwrapCall` for now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AstCheck {
    /// Flag `.unwrap()` / `.expect()` method calls outside of test
    /// contexts (`#[cfg(test)]` modules and `#[test]` functions).
    /// Names accepted in TOML: `rust/unwrap-call`, `rust/unwrap`.
    RustUnwrapCall,
    /// Flag `panic!`, `unimplemented!`, `todo!`, `unreachable!`
    /// macro invocations outside test contexts. Same test-aware
    /// scoping as `RustUnwrapCall`.
    /// Names accepted in TOML: `rust/panic-macro`, `rust/panic`.
    RustPanicMacro,
}

impl AstCheck {
    fn from_toml(s: &str) -> Option<Self> {
        match s {
            "rust/unwrap-call" | "rust/unwrap" => Some(Self::RustUnwrapCall),
            "rust/panic-macro" | "rust/panic" => Some(Self::RustPanicMacro),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warn,
    Block,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Block => "block",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub path: String,
    pub line: usize,
    pub message: String,
}

// ───────────────────────── on-disk shape ─────────────────────────────

#[derive(Default, Deserialize)]
struct RulesFile {
    #[serde(default)]
    code: Option<BTreeMap<String, RuleSection>>,
    #[serde(default)]
    agent_use: Option<RuleSection>,
    #[serde(default)]
    lints: Vec<LintFile>,
}

#[derive(Clone, Default, Deserialize)]
struct RuleSection {
    #[serde(default)]
    rules: Vec<String>,
}

#[derive(Deserialize)]
struct LintFile {
    name: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    deny: Option<String>,
    #[serde(default)]
    require: Option<String>,
    #[serde(default)]
    preceding: Option<String>,
    /// Built-in AST check identifier. Mutually exclusive with
    /// `deny` / `require`. See `AstCheck::from_toml` for accepted
    /// values (e.g. `rust/unwrap-call`, `rust/panic-macro`).
    #[serde(default)]
    ast: Option<String>,
}

// ───────────────────────── loading ───────────────────────────────────

/// The user-level rules text and where it came from (for `!rules`):
/// the `rules` config document, or the `$KLUDGE_RULES_PATH` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserRules {
    pub label: String,
    pub text: String,
}

/// The built-in `rules` document: empty, the shape in comments.
pub const DEFAULT_RULES_TOML: &str = r#"# kludge user rules (the `rules` config document). A repo's own
# .kludge/rules.toml is merged on top. Edit with `kludge config edit rules`.
#
# [agent_use]
# rules = ["Prefer small, focused diffs."]
#
# [code.style]
# rules = ["No unwrap() outside tests."]
#
# [[lints]]
# name     = "no-dbg"
# message  = "remove dbg! before committing"
# severity = "warn"
# paths    = ["**/*.rs"]
# deny     = 'dbg!\('
"#;

/// `$KLUDGE_RULES_PATH`, when set: an explicit user-rules file that wins
/// over the store. For tests and isolated daemons only.
pub fn user_rules_override() -> Option<PathBuf> {
    std::env::var_os("KLUDGE_RULES_PATH")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

impl Rules {
    /// Validate a user `rules` document: `Err` is the TOML / schema error.
    pub fn parse_user(text: &str) -> Result<(), String> {
        toml::from_str::<RulesFile>(text)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Merge the user rules (`user`: the `rules` document's text, handed
    /// in by the caller that owns the config store) with the project
    /// file. Missing pieces are treated as empty; parse errors come back
    /// alongside the (possibly partial) merged rules so the chat can
    /// surface them as warnings.
    ///
    /// `ctx` supplies the directory the project-rules search starts
    /// from, so two daemon sessions in different repos each pick up
    /// their own `.kludge/rules.toml`.
    pub fn load(ctx: &SessionCtx, user_rules: Option<&UserRules>) -> (Self, Vec<String>) {
        let mut warnings: Vec<String> = Vec::new();
        let mut user = RulesFile::default();
        let mut user_label: Option<String> = None;
        let mut project = RulesFile::default();
        let mut project_path: Option<PathBuf> = None;

        if let Some(u) = user_rules {
            match toml::from_str::<RulesFile>(&u.text) {
                Ok(f) => {
                    // An empty document is "no user rules", not a source.
                    if f.agent_use.is_some() || f.code.is_some() || !f.lints.is_empty() {
                        user_label = Some(u.label.clone());
                    }
                    user = f;
                }
                Err(e) => warnings.push(format!("user rules ({}): {e}", u.label)),
            }
        }

        if let Some(p) = find_project_rules(ctx.cwd()) {
            match std::fs::read_to_string(&p) {
                Ok(text) => match toml::from_str::<RulesFile>(&text) {
                    Ok(f) => {
                        project = f;
                        project_path = Some(p);
                    }
                    Err(e) => warnings.push(format!("project rules.toml: {e}")),
                },
                Err(e) => warnings.push(format!("project rules.toml: {e}")),
            }
        }

        let mut rules = Rules::default();

        // Merge sections — concat user → project, dedup case-sensitive.
        push_section(&mut rules.sections, "agent_use", user.agent_use.clone());
        push_section(&mut rules.sections, "agent_use", project.agent_use.clone());
        if let Some(map) = user.code.as_ref() {
            for (k, v) in map {
                let key = format!("code.{k}");
                push_section(&mut rules.sections, &key, Some(v.clone()));
            }
        }
        if let Some(map) = project.code.as_ref() {
            for (k, v) in map {
                let key = format!("code.{k}");
                push_section(&mut rules.sections, &key, Some(v.clone()));
            }
        }
        for entries in rules.sections.values_mut() {
            dedup_in_place(entries);
        }

        // Compile lints — user first, then project. Bad regexes are
        // skipped with a warning so one broken rule doesn't disable
        // the rest.
        for raw in user.lints.into_iter().chain(project.lints.into_iter()) {
            match LintRule::compile(raw) {
                Ok(l) => rules.lints.push(l),
                Err(e) => warnings.push(e),
            }
        }

        if let Some(l) = user_label {
            rules.sources.push(l);
        }
        if let Some(p) = project_path {
            rules.sources.push(p.display().to_string());
        }
        (rules, warnings)
    }

    /// Render every text rule as a single string suitable for
    /// prepending to an agent's system prompt. Used by Phase D/E
    /// when the coder loop dispatches to the planner / coder /
    /// reviewer roles.
    #[allow(dead_code)]
    pub fn system_prompt(&self) -> String {
        if self.sections.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        out.push_str("[kludge rules - observe these for every change]\n");
        for (section, rules) in &self.sections {
            if rules.is_empty() {
                continue;
            }
            out.push_str(&format!("\n## {section}\n"));
            for rule in rules {
                out.push_str(&format!("- {rule}\n"));
            }
        }
        out
    }

    /// Number of distinct text-rule entries across every section.
    pub fn rule_count(&self) -> usize {
        self.sections.values().map(|v| v.len()).sum()
    }

    /// Run every applicable lint over a single file. `path` is treated
    /// as repo-relative for glob matching. AST-tagged lints dispatch
    /// to the per-language AST runner (currently Rust via `syn`);
    /// every other lint stays on the per-line regex path.
    pub fn lint_file(&self, path: &str, content: &str) -> Vec<Finding> {
        let mut findings = Vec::new();
        // Parse once per file when *any* applicable AST lint targets it.
        // Failed parse → emit a single info finding so the user knows
        // the file was skipped, but don't gate the regex lints.
        let rust_ast: Option<Result<syn::File, syn::Error>> = if self
            .lints
            .iter()
            .any(|l| matches!(l.ast, Some(AstCheck::RustUnwrapCall | AstCheck::RustPanicMacro))
                && l.matches_path(path))
        {
            Some(syn::parse_file(content))
        } else {
            None
        };
        for lint in &self.lints {
            if !lint.matches_path(path) {
                continue;
            }
            if let Some(check) = lint.ast {
                let Some(parse) = rust_ast.as_ref() else { continue };
                match parse {
                    Ok(file) => {
                        let mut visitor = ast_visitor::AstVisitor::new(check, lint, path);
                        syn::visit::Visit::visit_file(&mut visitor, file);
                        findings.extend(visitor.findings);
                    }
                    Err(e) => {
                        // One info-level finding per parse failure, on
                        // the offending line if syn reports it.
                        let line = e.span().start().line.max(1);
                        findings.push(Finding {
                            rule: lint.name.clone(),
                            severity: Severity::Info,
                            path: path.to_string(),
                            line,
                            message: format!(
                                "ast lint skipped - parse error: {e}"
                            ),
                        });
                    }
                }
                continue;
            }
            let lines: Vec<&str> = content.lines().collect();
            for (idx, line) in lines.iter().enumerate() {
                if let Some(re) = lint.deny.as_ref()
                    && re.is_match(line)
                {
                    findings.push(Finding {
                        rule: lint.name.clone(),
                        severity: lint.severity,
                        path: path.to_string(),
                        line: idx + 1,
                        message: lint.message.clone(),
                    });
                }
                if let Some(re) = lint.require.as_ref()
                    && re.is_match(line)
                {
                    let prev_ok = match (&lint.preceding, idx) {
                        (None, _) => true,
                        (Some(_), 0) => false,
                        (Some(prec), _) => prec.is_match(lines[idx - 1]),
                    };
                    if !prev_ok {
                        findings.push(Finding {
                            rule: lint.name.clone(),
                            severity: lint.severity,
                            path: path.to_string(),
                            line: idx + 1,
                            message: lint.message.clone(),
                        });
                    }
                }
            }
        }
        findings
    }
}

impl LintRule {
    fn compile(raw: LintFile) -> Result<Self, String> {
        let severity = match raw.severity.as_deref() {
            Some("info") => Severity::Info,
            Some("warn") | Some("warning") | None => Severity::Warn,
            Some("block") | Some("error") => Severity::Block,
            Some(other) => {
                return Err(format!(
                    "lint `{}`: unknown severity {other:?} (info/warn/block)",
                    raw.name
                ));
            }
        };
        let mut paths = GlobSetBuilder::new();
        let mut exclude = GlobSetBuilder::new();
        for p in &raw.paths {
            paths.add(Glob::new(p).map_err(|e| format!("lint `{}`: {}", raw.name, e))?);
        }
        for p in &raw.exclude {
            exclude.add(Glob::new(p).map_err(|e| format!("lint `{}`: {}", raw.name, e))?);
        }
        let paths = paths.build().map_err(|e| format!("lint `{}`: {e}", raw.name))?;
        let exclude = exclude
            .build()
            .map_err(|e| format!("lint `{}`: {e}", raw.name))?;
        let ast = match raw.ast.as_deref() {
            None => None,
            Some(id) => match AstCheck::from_toml(id) {
                Some(c) => Some(c),
                None => {
                    return Err(format!(
                        "lint `{}`: unknown ast check {id:?} (e.g. rust/unwrap-call)",
                        raw.name
                    ));
                }
            },
        };
        if ast.is_some() && (raw.deny.is_some() || raw.require.is_some()) {
            return Err(format!(
                "lint `{}`: cannot mix `ast` with `deny` / `require` - pick one engine",
                raw.name
            ));
        }
        let deny = raw
            .deny
            .as_deref()
            .map(Regex::new)
            .transpose()
            .map_err(|e| format!("lint `{}` deny: {e}", raw.name))?;
        let require = raw
            .require
            .as_deref()
            .map(Regex::new)
            .transpose()
            .map_err(|e| format!("lint `{}` require: {e}", raw.name))?;
        let preceding = raw
            .preceding
            .as_deref()
            .map(Regex::new)
            .transpose()
            .map_err(|e| format!("lint `{}` preceding: {e}", raw.name))?;
        Ok(LintRule {
            name: raw.name,
            message: raw.message,
            severity,
            paths,
            exclude,
            deny,
            require,
            preceding,
            ast,
        })
    }

    fn matches_path(&self, path: &str) -> bool {
        if !self.paths.is_empty() && !self.paths.is_match(path) {
            return false;
        }
        if !self.exclude.is_empty() && self.exclude.is_match(path) {
            return false;
        }
        true
    }
}

// ───────────────────────── AST lint visitor ─────────────────────────

/// `syn::visit::Visit` implementation that walks a Rust file emitting
/// findings for the configured `AstCheck`. Tracks a `test_depth`
/// counter so descendants of `#[cfg(test)]` modules and `#[test]`
/// functions are skipped — only "production" code earns a finding.
mod ast_visitor {
    use super::{AstCheck, Finding, LintRule};
    use syn::spanned::Spanned;
    use syn::visit::{self, Visit};

    pub(super) struct AstVisitor<'a> {
        check: AstCheck,
        lint: &'a LintRule,
        path: &'a str,
        test_depth: usize,
        pub findings: Vec<Finding>,
    }

    impl<'a> AstVisitor<'a> {
        pub fn new(check: AstCheck, lint: &'a LintRule, path: &'a str) -> Self {
            Self {
                check,
                lint,
                path,
                test_depth: 0,
                findings: Vec::new(),
            }
        }

        fn in_test(&self) -> bool {
            self.test_depth > 0
        }

        fn emit(&mut self, line: usize, suffix: Option<&str>) {
            let message = match suffix {
                Some(s) => format!("{} ({s})", self.lint.message),
                None => self.lint.message.clone(),
            };
            self.findings.push(Finding {
                rule: self.lint.name.clone(),
                severity: self.lint.severity,
                path: self.path.to_string(),
                line: line.max(1),
                message,
            });
        }
    }

    /// True if any attribute is `#[cfg(test)]` (or its variants
    /// `#[cfg(any(test, ...))]`, `#[cfg(all(test, ...))]`).
    fn is_cfg_test(attrs: &[syn::Attribute]) -> bool {
        attrs.iter().any(|a| {
            if !a.path().is_ident("cfg") {
                return false;
            }
            let mut found = false;
            let _ = a.parse_nested_meta(|m| {
                if m.path.is_ident("test") {
                    found = true;
                }
                Ok(())
            });
            found
        })
    }

    /// True if the attribute set contains `#[test]`.
    fn is_test_attr(attrs: &[syn::Attribute]) -> bool {
        attrs.iter().any(|a| a.path().is_ident("test"))
    }

    impl<'ast> Visit<'ast> for AstVisitor<'_> {
        fn visit_item_mod(&mut self, i: &'ast syn::ItemMod) {
            let scoped = is_cfg_test(&i.attrs);
            if scoped {
                self.test_depth += 1;
            }
            visit::visit_item_mod(self, i);
            if scoped {
                self.test_depth -= 1;
            }
        }

        fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
            let scoped = is_test_attr(&i.attrs) || is_cfg_test(&i.attrs);
            if scoped {
                self.test_depth += 1;
            }
            visit::visit_item_fn(self, i);
            if scoped {
                self.test_depth -= 1;
            }
        }

        fn visit_expr_method_call(&mut self, i: &'ast syn::ExprMethodCall) {
            if matches!(self.check, AstCheck::RustUnwrapCall) && !self.in_test() {
                let name = i.method.to_string();
                if matches!(name.as_str(), "unwrap" | "expect") {
                    let line = i.method.span().start().line;
                    self.emit(line, Some(&format!(".{name}()")));
                }
            }
            visit::visit_expr_method_call(self, i);
        }

        fn visit_macro(&mut self, i: &'ast syn::Macro) {
            if matches!(self.check, AstCheck::RustPanicMacro) && !self.in_test() {
                let last = i
                    .path
                    .segments
                    .last()
                    .map(|s| s.ident.to_string())
                    .unwrap_or_default();
                if matches!(
                    last.as_str(),
                    "panic" | "unimplemented" | "todo" | "unreachable"
                ) {
                    let line = i.path.span().start().line;
                    self.emit(line, Some(&format!("{last}!")));
                }
            }
            visit::visit_macro(self, i);
        }
    }
}

// ───────────────────────── helpers ───────────────────────────────────

/// Walk up from the session's directory looking for
/// `.kludge/rules.toml`. Takes the start directory explicitly rather
/// than reading the process cwd, which under the daemon belongs to the
/// server rather than to any client.
fn find_project_rules(from: &Path) -> Option<PathBuf> {
    let mut dir: &Path = from;
    loop {
        let candidate = dir.join(".kludge").join("rules.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        match dir.parent() {
            Some(p) => dir = p,
            None => return None,
        }
    }
}

fn push_section(
    out: &mut BTreeMap<String, Vec<String>>,
    key: &str,
    section: Option<RuleSection>,
) {
    let Some(section) = section else { return };
    if section.rules.is_empty() {
        return;
    }
    out.entry(key.to_string())
        .or_insert_with(Vec::new)
        .extend(section.rules.into_iter());
}

fn dedup_in_place(v: &mut Vec<String>) {
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    v.retain(|s| seen.insert(s.clone()));
}

#[cfg(test)]
mod ast_lint_tests {
    use super::*;

    /// Build a `Rules` with a single AST-tagged lint, skipping the
    /// on-disk loader so tests stay self-contained.
    fn rules_with_ast(check: AstCheck, name: &str) -> Rules {
        let lint = LintRule {
            name: name.to_string(),
            message: name.to_string(),
            severity: Severity::Warn,
            paths: GlobSetBuilder::new().build().unwrap(),
            exclude: GlobSetBuilder::new().build().unwrap(),
            deny: None,
            require: None,
            preceding: None,
            ast: Some(check),
        };
        Rules { sections: BTreeMap::new(), lints: vec![lint], sources: vec![] }
    }

    #[test]
    fn unwrap_in_production_flagged() {
        let src = r#"
            fn run() {
                let x = Some(1);
                let _ = x.unwrap();
            }
        "#;
        let r = rules_with_ast(AstCheck::RustUnwrapCall, "no-unwrap");
        let f = r.lint_file("src/lib.rs", src);
        assert_eq!(f.len(), 1, "got: {f:?}");
        assert!(f[0].message.contains(".unwrap()"));
    }

    #[test]
    fn unwrap_in_test_fn_skipped() {
        let src = r#"
            #[test]
            fn it_works() {
                let x = Some(1);
                let _ = x.unwrap();
            }
        "#;
        let r = rules_with_ast(AstCheck::RustUnwrapCall, "no-unwrap");
        assert_eq!(r.lint_file("src/lib.rs", src).len(), 0);
    }

    #[test]
    fn unwrap_in_cfg_test_module_skipped() {
        let src = r#"
            #[cfg(test)]
            mod tests {
                fn helper() {
                    let x: Option<i32> = Some(1);
                    let _ = x.unwrap();
                }
            }
        "#;
        let r = rules_with_ast(AstCheck::RustUnwrapCall, "no-unwrap");
        assert_eq!(r.lint_file("src/lib.rs", src).len(), 0);
    }

    #[test]
    fn expect_is_also_flagged() {
        let src = r#"
            fn run() {
                let x = Some(1);
                let _ = x.expect("uh oh");
            }
        "#;
        let r = rules_with_ast(AstCheck::RustUnwrapCall, "no-unwrap");
        let f = r.lint_file("src/lib.rs", src);
        assert_eq!(f.len(), 1);
        assert!(f[0].message.contains(".expect()"));
    }

    #[test]
    fn panic_macro_flagged() {
        let src = r#"
            fn run() {
                panic!("oops");
            }
        "#;
        let r = rules_with_ast(AstCheck::RustPanicMacro, "no-panic");
        let f = r.lint_file("src/lib.rs", src);
        assert_eq!(f.len(), 1);
        assert!(f[0].message.contains("panic!"));
    }

    #[test]
    fn panic_macro_in_test_skipped() {
        let src = r#"
            #[test]
            fn smoke() {
                panic!("intentional");
            }
        "#;
        let r = rules_with_ast(AstCheck::RustPanicMacro, "no-panic");
        assert_eq!(r.lint_file("src/lib.rs", src).len(), 0);
    }

    #[test]
    fn todo_unreachable_unimplemented_all_caught() {
        let src = r#"
            fn a() { todo!() }
            fn b() { unimplemented!() }
            fn c() { unreachable!() }
        "#;
        let r = rules_with_ast(AstCheck::RustPanicMacro, "no-panic");
        let f = r.lint_file("src/lib.rs", src);
        assert_eq!(f.len(), 3);
    }

    #[test]
    fn parse_failure_emits_info_finding() {
        let src = "fn broken( {"; // un-parseable
        let r = rules_with_ast(AstCheck::RustUnwrapCall, "no-unwrap");
        let f = r.lint_file("src/lib.rs", src);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Info);
        assert!(f[0].message.contains("parse error"));
    }

    #[test]
    fn ast_with_deny_rejected_at_compile_time() {
        let raw = LintFile {
            name: "bad".into(),
            message: "".into(),
            severity: None,
            paths: vec![],
            exclude: vec![],
            deny: Some("foo".into()),
            require: None,
            preceding: None,
            ast: Some("rust/unwrap-call".into()),
        };
        let err = LintRule::compile(raw).unwrap_err();
        assert!(err.contains("cannot mix"), "got: {err}");
    }

    #[test]
    fn unknown_ast_check_rejected() {
        let raw = LintFile {
            name: "bad".into(),
            message: "".into(),
            severity: None,
            paths: vec![],
            exclude: vec![],
            deny: None,
            require: None,
            preceding: None,
            ast: Some("python/no-print".into()),
        };
        let err = LintRule::compile(raw).unwrap_err();
        assert!(err.contains("unknown ast check"), "got: {err}");
    }
}
