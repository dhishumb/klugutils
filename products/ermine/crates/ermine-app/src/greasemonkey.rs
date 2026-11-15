//! Greasemonkey scripts (qutebrowser's `greasemonkey.py`): `~/.ermine/greasemonkey/*.js`
//! with the `// ==UserScript==` header. Scripts are bundled into one page script that is
//! installed per tab through DevTools (`Page.addScriptToEvaluateOnNewDocument`), so each
//! document (frames included) decides at load time which scripts match its URL and when
//! to run them (`@run-at`). Pattern matching happens in the page, with the globs and
//! match patterns converted to regular expressions here.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Script {
    pub name: String,
    pub namespace: String,
    pub version: String,
    pub description: String,
    /// `@include` globs (or `/regex/`), converted to regex source.
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
    /// `@match` / `@exclude-match` Chromium patterns, converted to regex source.
    pub matches: Vec<String>,
    pub exclude_matches: Vec<String>,
    /// `document-start`, `document-end` (default) or `document-idle`.
    pub run_at: String,
    pub noframes: bool,
    pub requires: Vec<String>,
    pub source: String,
}

/// Script directories, first match wins for `@require` lookups.
pub fn dirs() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    vec![
        crate::ermine_dir().join("greasemonkey"),
        home.join(".local")
            .join("share")
            .join("qutebrowser")
            .join("greasemonkey"),
    ]
}

/// Parse the `==UserScript==` header and the body.
pub fn parse(source: &str) -> Script {
    let mut s = Script {
        run_at: "document-end".into(),
        source: source.to_string(),
        ..Default::default()
    };
    let mut in_header = false;
    for line in source.lines() {
        let line = line.trim();
        if line.starts_with("// ==UserScript==") {
            in_header = true;
            continue;
        }
        if line.starts_with("// ==/UserScript==") {
            break;
        }
        if !in_header {
            continue;
        }
        let Some(rest) = line.strip_prefix("//") else {
            continue;
        };
        let rest = rest.trim();
        let Some(rest) = rest.strip_prefix('@') else {
            continue;
        };
        let (key, value) = rest
            .split_once(char::is_whitespace)
            .map(|(k, v)| (k, v.trim()))
            .unwrap_or((rest, ""));
        match key {
            "name" => s.name = value.to_string(),
            "namespace" => s.namespace = value.to_string(),
            "version" => s.version = value.to_string(),
            "description" => s.description = value.to_string(),
            "include" => s.includes.push(glob_to_regex(value)),
            "exclude" => s.excludes.push(glob_to_regex(value)),
            "match" => s.matches.push(match_to_regex(value)),
            "exclude-match" | "exclude_match" => s.exclude_matches.push(match_to_regex(value)),
            "run-at" => s.run_at = value.to_string(),
            "noframes" => s.noframes = true,
            "require" => s.requires.push(value.to_string()),
            _ => {}
        }
    }
    if s.includes.is_empty() && s.matches.is_empty() {
        s.includes.push(glob_to_regex("*"));
    }
    s
}

fn regex_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if "\\^$.|?*+()[]{}".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Greasemonkey `@include` syntax: `*` wildcards, or `/regex/`.
pub fn glob_to_regex(pattern: &str) -> String {
    if pattern.len() > 1 && pattern.starts_with('/') && pattern.ends_with('/') {
        return pattern[1..pattern.len() - 1].to_string();
    }
    let mut out = String::from("^");
    for part in pattern.split('*') {
        if !out.ends_with('^') || out.len() > 1 {
            // Not the first part: a `*` preceded it.
        }
        out.push_str(&regex_escape(part));
        out.push_str(".*");
    }
    // Drop the trailing `.*` added after the last part.
    out.truncate(out.len() - 2);
    out.push('$');
    out
}

/// Chromium match pattern (`<scheme>://<host>/<path>`) to a regex; `<all_urls>` matches all.
pub fn match_to_regex(pattern: &str) -> String {
    if pattern == "<all_urls>" {
        return "^(https?|ftp|file|ws|wss)://.*$".into();
    }
    let Some((scheme, rest)) = pattern.split_once("://") else {
        return glob_to_regex(pattern);
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, "*"));
    let scheme_re = if scheme == "*" {
        "(https?)".to_string()
    } else {
        regex_escape(scheme)
    };
    let host_re = if host == "*" {
        "[^/]*".to_string()
    } else if let Some(base) = host.strip_prefix("*.") {
        format!("([^/]*\\.)?{}", regex_escape(base))
    } else {
        regex_escape(host)
    };
    let path_re = {
        let mut out = String::new();
        for (i, part) in path.split('*').enumerate() {
            if i > 0 {
                out.push_str(".*");
            }
            out.push_str(&regex_escape(part));
        }
        out
    };
    format!("^{scheme_re}://{host_re}/{path_re}$")
}

/// Load every `*.js` (and `*.user.js`) from the script directories.
pub fn load_all() -> (Vec<Script>, Vec<String>) {
    let mut scripts = Vec::new();
    let mut warnings = Vec::new();
    for dir in dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "js"))
            .collect();
        paths.sort();
        for path in paths {
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let mut script = parse(&text);
                    if script.name.is_empty() {
                        script.name = path
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                    }
                    inline_requires(&mut script, &dir, &mut warnings);
                    scripts.push(script);
                }
                Err(e) => warnings.push(format!("{}: {e}", path.display())),
            }
        }
    }
    (scripts, warnings)
}

/// Where `@require VALUE` may be read from: `<dir>/requires/` only, by the URL's (or
/// path's) last segment, or by a relative path below it. Nothing is fetched from the
/// network, and an absolute path, `~` or `..` is never followed: a script copied from
/// the web must not be able to pull a local file (`~/.ssh/...`) into every page.
fn require_candidates(dir: &Path, req: &str) -> Vec<PathBuf> {
    let requires = dir.join("requires");
    let mut out = Vec::new();
    let name = req.rsplit(['/', '\\']).next().unwrap_or(req);
    if !name.is_empty() && name != "." && name != ".." {
        out.push(requires.join(name));
    }
    let relative = !req.contains("://")
        && !req.starts_with(['/', '~', '\\'])
        && Path::new(req)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
    if relative && req.contains('/') {
        out.push(requires.join(req));
    }
    out
}

/// `@require`: a file under `<dir>/requires/` (`require_candidates`).
fn inline_requires(script: &mut Script, dir: &Path, warnings: &mut Vec<String>) {
    let mut prefix = String::new();
    for req in &script.requires {
        let candidates = require_candidates(dir, req);
        match candidates
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
        {
            Some(text) => {
                prefix.push_str(&text);
                prefix.push('\n');
            }
            None => warnings.push(format!(
                "{}: @require {req} not found under {}/requires/",
                script.name,
                dir.display()
            )),
        }
    }
    if !prefix.is_empty() {
        script.source = format!("{prefix}{}", script.source);
    }
}

const RUNTIME_JS: &str = include_str!("js/greasemonkey.js");

/// The page script: the runtime with the script table filled in.
pub fn bundle(scripts: &[Script], version: &str) -> String {
    let table: Vec<serde_json::Value> = scripts
        .iter()
        .map(|s| {
            serde_json::json!({
                "name": s.name,
                "namespace": s.namespace,
                "version": s.version,
                "description": s.description,
                "includes": s.includes,
                "excludes": s.excludes,
                "matches": s.matches,
                "excludeMatches": s.exclude_matches,
                "runAt": s.run_at,
                "noframes": s.noframes,
                "source": s.source,
            })
        })
        .collect();
    RUNTIME_JS
        .replace(
            "__ERMINE_SCRIPTS__",
            &serde_json::to_string(&table).unwrap_or_default(),
        )
        .replace("__ERMINE_VERSION__", version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_parsing() {
        let s = parse(
            "// ==UserScript==\n// @name  Test script\n// @namespace ns\n// @include *://example.com/*\n\
             // @match https://*.example.org/path*\n// @exclude /^https:\\/\\/x\\//\n// @run-at document-start\n\
             // @noframes\n// @require lib.js\n// ==/UserScript==\nconsole.log('hi');\n",
        );
        assert_eq!(s.name, "Test script");
        assert_eq!(s.namespace, "ns");
        assert_eq!(s.includes, vec!["^.*://example\\.com/.*$"]);
        assert_eq!(s.matches, vec!["^https://([^/]*\\.)?example\\.org/path.*$"]);
        assert_eq!(s.excludes, vec!["^https:\\/\\/x\\/"]);
        assert_eq!(s.run_at, "document-start");
        assert!(s.noframes);
        assert_eq!(s.requires, vec!["lib.js"]);
    }

    #[test]
    fn defaults_and_patterns() {
        let s = parse("no header");
        assert_eq!(s.includes, vec!["^.*$"]);
        assert_eq!(s.run_at, "document-end");
        assert_eq!(
            match_to_regex("<all_urls>"),
            "^(https?|ftp|file|ws|wss)://.*$"
        );
        assert_eq!(match_to_regex("*://*/*"), "^(https?)://[^/]*/.*$");
        assert_eq!(glob_to_regex("http://a.b/*.php"), "^http://a\\.b/.*\\.php$");
    }

    #[test]
    fn requires_stay_in_the_requires_dir() {
        let dir = Path::new("/gm");
        let r = |req: &str| require_candidates(dir, req);
        assert_eq!(r("lib.js"), vec![PathBuf::from("/gm/requires/lib.js")]);
        assert_eq!(
            r("https://cdn.example/jquery/3.7/jquery.min.js"),
            vec![PathBuf::from("/gm/requires/jquery.min.js")]
        );
        assert_eq!(
            r("vendor/lib.js"),
            vec![
                PathBuf::from("/gm/requires/lib.js"),
                PathBuf::from("/gm/requires/vendor/lib.js")
            ]
        );
        for hostile in [
            "/etc/passwd",
            "~/.ssh/id_ed25519",
            "../../.ssh/id_ed25519",
            "file:///Users/me/.ssh/id_ed25519",
            "..",
            "a/../../b",
        ] {
            for p in r(hostile) {
                assert!(p.starts_with("/gm/requires/"), "{hostile}: {}", p.display());
                assert!(
                    p.components().all(|c| c != std::path::Component::ParentDir),
                    "{hostile}: {}",
                    p.display()
                );
            }
        }
    }

    /// Ermine's own pages are privileged (they hold the page-action token): user scripts,
    /// even `@include *` ones, never run there, nor in Chromium's (the PDF viewer).
    #[test]
    fn runtime_skips_ermine_pages() {
        let b = bundle(&[parse("1;")], "0.0.0");
        assert!(b.contains("/^(ermine|qute|chrome|chrome-extension|devtools):/i"));
        assert!(b.contains("own.test(href) || own.test(String(window.origin))"));
    }

    #[test]
    fn bundle_embeds_table() {
        let s = parse("// ==UserScript==\n// @name x\n// ==/UserScript==\n1;");
        let b = bundle(&[s], "0.0.0");
        assert!(b.contains("\"name\":\"x\""));
        assert!(!b.contains("__ERMINE_SCRIPTS__"));
    }
}
