//! Package manifests (K2, `docs/plans/kg-slice-2.md` section 3): the
//! package a repo declares and its direct dependencies, read from
//! `Cargo.toml`, `pyproject.toml`, `requirements*.txt`, `package.json`
//! and `go.mod`. Pure: text in, [`Manifest`] out; the run reads the
//! files (the root's and those up to two directories down - a
//! monorepo's `crates/*/Cargo.toml`, `packages/*/package.json`).

use crate::hub::Dep;

/// What one manifest declares.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    /// The manifest, repo-relative.
    pub path: String,
    /// The package's own name, when the manifest names one.
    pub package: Option<String>,
    pub deps: Vec<Dep>,
    /// Entry points the manifest names: `(path, label)` (`package.json`
    /// `main` / `bin` / `scripts.start`, Cargo `[[bin]]`).
    pub entries: Vec<(String, String)>,
}

/// Whether a file named `name` is a manifest [`parse`] reads.
pub fn is_manifest(name: &str) -> bool {
    matches!(
        name,
        "Cargo.toml" | "pyproject.toml" | "package.json" | "go.mod"
    ) || (name.starts_with("requirements") && name.ends_with(".txt"))
}

/// The manifest at `rel` (repo-relative) with `text`; `None` for a file
/// that is not one or does not parse.
pub fn parse(rel: &str, text: &str) -> Option<Manifest> {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let mut m = match name {
        "Cargo.toml" => cargo(text)?,
        "pyproject.toml" => pyproject(text)?,
        "package.json" => package_json(text)?,
        "go.mod" => go_mod(text),
        n if is_manifest(n) => requirements(text, n),
        _ => return None,
    };
    m.path = rel.to_string();
    for d in &mut m.deps {
        d.manifest = rel.to_string();
    }
    let dir = rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    for (p, _) in &mut m.entries {
        if p.is_empty() {
            *p = rel.to_string();
        } else if !dir.is_empty() {
            *p = format!("{dir}/{}", p.trim_start_matches("./"));
        } else {
            *p = p.trim_start_matches("./").to_string();
        }
    }
    Some(m)
}

/// The name a package is compared by: lowercase, `_` and `.` as `-`
/// (PEP 503; Cargo and npm names compare the same way here).
pub fn normalize(name: &str) -> String {
    name.trim()
        .to_lowercase()
        .chars()
        .map(|c| if c == '_' || c == '.' { '-' } else { c })
        .collect()
}

fn dep(name: &str, version: Option<String>, kind: &str) -> Dep {
    Dep {
        name: name.trim().to_string(),
        version: version.filter(|v| !v.trim().is_empty()),
        kind: kind.to_string(),
        manifest: String::new(),
    }
}

/// A TOML dependency value's version: `"1.0"`, `{ version = "1.0" }`;
/// `None` for a path / git / workspace dependency.
fn toml_version(v: &toml::Value) -> Option<String> {
    match v {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Table(t) => t.get("version").and_then(|v| v.as_str()).map(String::from),
        _ => None,
    }
}

fn toml_deps(table: Option<&toml::Value>, kind: &str, out: &mut Vec<Dep>) {
    let Some(t) = table.and_then(|t| t.as_table()) else {
        return;
    };
    for (name, v) in t {
        out.push(dep(name, toml_version(v), kind));
    }
}

fn cargo(text: &str) -> Option<Manifest> {
    let v: toml::Value = toml::from_str(text).ok()?;
    let mut m = Manifest {
        package: v
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
            .map(String::from),
        ..Default::default()
    };
    toml_deps(v.get("dependencies"), "runtime", &mut m.deps);
    toml_deps(v.get("dev-dependencies"), "dev", &mut m.deps);
    toml_deps(
        v.get("workspace").and_then(|w| w.get("dependencies")),
        "runtime",
        &mut m.deps,
    );
    if let Some(bins) = v.get("bin").and_then(|b| b.as_array()) {
        for b in bins {
            let name = b.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let path = b
                .get("path")
                .and_then(|p| p.as_str())
                .map(String::from)
                .unwrap_or_else(|| format!("src/bin/{name}.rs"));
            m.entries.push((path, format!("[[bin]] {name}")));
        }
    }
    Some(m)
}

/// A PEP 508 requirement's name and the version part after it (extras
/// and markers dropped): `fastapi[all]>=0.100; python_version>'3'` ->
/// `("fastapi", ">=0.100")`.
pub fn pep508(req: &str) -> Option<(String, Option<String>)> {
    let req = req.trim();
    let end = req
        .find(|c: char| " [<>=!~;(@".contains(c))
        .unwrap_or(req.len());
    let name = req[..end].trim();
    if name.is_empty() {
        return None;
    }
    let mut rest = &req[end..];
    if let Some(r) = rest.trim_start().strip_prefix('[') {
        rest = r.split_once(']').map(|(_, a)| a).unwrap_or("");
    }
    let rest = rest.split(';').next().unwrap_or("").trim();
    let rest = rest.trim_start_matches('(').trim_end_matches(')').trim();
    let version = (!rest.is_empty() && !rest.starts_with('@')).then(|| rest.to_string());
    Some((name.to_string(), version))
}

fn pyproject(text: &str) -> Option<Manifest> {
    let v: toml::Value = toml::from_str(text).ok()?;
    let project = v.get("project");
    let poetry = v.get("tool").and_then(|t| t.get("poetry"));
    let mut m = Manifest {
        package: project
            .and_then(|p| p.get("name"))
            .or_else(|| poetry.and_then(|p| p.get("name")))
            .and_then(|n| n.as_str())
            .map(String::from),
        ..Default::default()
    };
    let strings = |a: Option<&toml::Value>, kind: &str, out: &mut Vec<Dep>| {
        for s in a
            .and_then(|a| a.as_array())
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str())
        {
            if let Some((name, ver)) = pep508(s) {
                out.push(dep(&name, ver, kind));
            }
        }
    };
    strings(
        project.and_then(|p| p.get("dependencies")),
        "runtime",
        &mut m.deps,
    );
    if let Some(groups) = project
        .and_then(|p| p.get("optional-dependencies"))
        .and_then(|g| g.as_table())
    {
        for list in groups.values() {
            strings(Some(list), "dev", &mut m.deps);
        }
    }
    if let Some(p) = poetry {
        let mut runtime = Vec::new();
        toml_deps(p.get("dependencies"), "runtime", &mut runtime);
        m.deps
            .extend(runtime.into_iter().filter(|d| d.name != "python"));
        toml_deps(p.get("dev-dependencies"), "dev", &mut m.deps);
        if let Some(groups) = p.get("group").and_then(|g| g.as_table()) {
            for g in groups.values() {
                toml_deps(g.get("dependencies"), "dev", &mut m.deps);
            }
        }
        if let Some(scripts) = p.get("scripts").and_then(|s| s.as_table()) {
            for (name, target) in scripts {
                let t = target.as_str().unwrap_or("");
                m.entries
                    .push((String::new(), format!("script {name} = {t}")));
            }
        }
    }
    if let Some(scripts) = project
        .and_then(|p| p.get("scripts"))
        .and_then(|s| s.as_table())
    {
        for (name, target) in scripts {
            let t = target.as_str().unwrap_or("");
            m.entries
                .push((String::new(), format!("script {name} = {t}")));
        }
    }
    Some(m)
}

fn requirements(text: &str, file_name: &str) -> Manifest {
    let lower = file_name.to_lowercase();
    let kind = if lower.contains("dev") || lower.contains("test") {
        "dev"
    } else {
        "runtime"
    };
    let mut m = Manifest::default();
    for line in text.lines() {
        let line = match line.find(" #") {
            Some(i) => &line[..i],
            None => line,
        }
        .trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('-') {
            continue;
        }
        if let Some((name, ver)) = pep508(line) {
            m.deps.push(dep(&name, ver, kind));
        }
    }
    m
}

fn package_json(text: &str) -> Option<Manifest> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let mut m = Manifest {
        package: v.get("name").and_then(|n| n.as_str()).map(String::from),
        ..Default::default()
    };
    for (key, kind) in [("dependencies", "runtime"), ("devDependencies", "dev")] {
        if let Some(o) = v.get(key).and_then(|d| d.as_object()) {
            for (name, ver) in o {
                m.deps.push(dep(name, ver.as_str().map(String::from), kind));
            }
        }
    }
    if let Some(main) = v.get("main").and_then(|s| s.as_str()) {
        m.entries.push((main.to_string(), format!("main: {main}")));
    }
    match v.get("bin") {
        Some(serde_json::Value::String(p)) => {
            m.entries.push((p.clone(), format!("bin: {p}")));
        }
        Some(serde_json::Value::Object(o)) => {
            for (name, p) in o {
                if let Some(p) = p.as_str() {
                    m.entries.push((p.to_string(), format!("bin {name}: {p}")));
                }
            }
        }
        _ => {}
    }
    if let Some(start) = v
        .get("scripts")
        .and_then(|s| s.get("start"))
        .and_then(|s| s.as_str())
    {
        m.entries
            .push((String::new(), format!("npm start: {start}")));
    }
    Some(m)
}

fn go_mod(text: &str) -> Manifest {
    let mut m = Manifest::default();
    let mut in_require = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(module) = line.strip_prefix("module ") {
            m.package = Some(module.trim().trim_matches('"').to_string());
            continue;
        }
        let req = if in_require {
            if line.starts_with(')') {
                in_require = false;
                continue;
            }
            line
        } else if line.starts_with("require (") || line == "require(" {
            in_require = true;
            continue;
        } else if let Some(r) = line.strip_prefix("require ") {
            r
        } else {
            continue;
        };
        // An indirect requirement is not one the module declares.
        if req.contains("// indirect") {
            continue;
        }
        let req = req.split("//").next().unwrap_or("").trim();
        let mut parts = req.split_whitespace();
        if let Some(name) = parts.next() {
            m.deps
                .push(dep(name, parts.next().map(String::from), "runtime"));
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names of `kind`, sorted (TOML / JSON maps may keep either
    /// order, by the features the workspace turns on).
    fn names(m: &Manifest, kind: &str) -> Vec<String> {
        let mut v: Vec<String> = m
            .deps
            .iter()
            .filter(|d| d.kind == kind)
            .map(|d| d.name.clone())
            .collect();
        v.sort();
        v
    }

    fn version(m: &Manifest, name: &str) -> Option<String> {
        m.deps
            .iter()
            .find(|d| d.name == name)
            .and_then(|d| d.version.clone())
    }

    #[test]
    fn cargo_toml() {
        let m = parse(
            "crates/api/Cargo.toml",
            r#"
[package]
name = "api-server"

[[bin]]
name = "apid"
path = "src/main.rs"

[dependencies]
serde = { version = "1.0", features = ["derive"] }
regex = "1"
shared = { path = "../shared" }

[dev-dependencies]
tempfile = "3"

[workspace.dependencies]
tokio = "1.40"
"#,
        )
        .unwrap();
        assert_eq!(m.package.as_deref(), Some("api-server"));
        assert_eq!(names(&m, "runtime"), ["regex", "serde", "shared", "tokio"]);
        assert_eq!(names(&m, "dev"), ["tempfile"]);
        assert_eq!(version(&m, "serde").as_deref(), Some("1.0"));
        assert_eq!(version(&m, "shared"), None);
        assert!(m.deps.iter().all(|d| d.manifest == "crates/api/Cargo.toml"));
        assert_eq!(
            m.entries,
            [(
                "crates/api/src/main.rs".to_string(),
                "[[bin]] apid".to_string()
            )]
        );
        assert!(parse("Cargo.toml", "not [ toml").is_none());
    }

    #[test]
    fn pyproject_toml() {
        let m = parse(
            "pyproject.toml",
            r#"
[project]
name = "billing"
dependencies = [
  "fastapi[all]>=0.100",
  "requests ; python_version > '3.8'",
  "pydantic (>=2,<3)",
  "web-lib",
]

[project.optional-dependencies]
test = ["pytest>=8"]

[project.scripts]
billing = "billing.cli:main"

[tool.poetry.dependencies]
python = "^3.11"
httpx = "^0.27"
"#,
        )
        .unwrap();
        assert_eq!(m.package.as_deref(), Some("billing"));
        assert_eq!(
            names(&m, "runtime"),
            ["fastapi", "httpx", "pydantic", "requests", "web-lib"]
        );
        assert_eq!(names(&m, "dev"), ["pytest"]);
        assert_eq!(version(&m, "fastapi").as_deref(), Some(">=0.100"));
        assert_eq!(version(&m, "requests"), None);
        assert_eq!(version(&m, "pydantic").as_deref(), Some(">=2,<3"));
        assert_eq!(version(&m, "httpx").as_deref(), Some("^0.27"));
        assert_eq!(
            m.entries,
            [(
                "pyproject.toml".to_string(),
                "script billing = billing.cli:main".to_string()
            )]
        );
    }

    #[test]
    fn requirements_txt() {
        let m = parse(
            "requirements-dev.txt",
            "# tools\n-r requirements.txt\n--index-url https://x\npytest==8.1  # pinned\n\nblack\nDjango>=4 ; python_version>'3'\n",
        )
        .unwrap();
        assert_eq!(names(&m, "dev"), ["Django", "black", "pytest"]);
        assert_eq!(version(&m, "pytest").as_deref(), Some("==8.1"));
        assert_eq!(m.package, None);
        let r = parse("requirements.txt", "flask\n").unwrap();
        assert_eq!(names(&r, "runtime"), ["flask"]);
    }

    #[test]
    fn package_json_file() {
        let m = parse(
            "packages/web/package.json",
            r#"{
  "name": "@acme/web",
  "main": "dist/index.js",
  "bin": { "webctl": "./bin/webctl.js" },
  "scripts": { "start": "node server.js", "test": "jest" },
  "dependencies": { "express": "^4.19", "billing-client": "workspace:*" },
  "devDependencies": { "jest": "^29" }
}"#,
        )
        .unwrap();
        assert_eq!(m.package.as_deref(), Some("@acme/web"));
        assert_eq!(names(&m, "runtime"), ["billing-client", "express"]);
        assert_eq!(names(&m, "dev"), ["jest"]);
        assert_eq!(
            m.entries,
            [
                (
                    "packages/web/dist/index.js".to_string(),
                    "main: dist/index.js".to_string()
                ),
                (
                    "packages/web/bin/webctl.js".to_string(),
                    "bin webctl: ./bin/webctl.js".to_string()
                ),
                (
                    "packages/web/package.json".to_string(),
                    "npm start: node server.js".to_string()
                ),
            ]
        );
        assert!(parse("package.json", "{ nope").is_none());
    }

    #[test]
    fn go_mod_file() {
        let m = parse(
            "go.mod",
            "module github.com/acme/api\n\ngo 1.22\n\nrequire github.com/pkg/errors v0.9.1\n\nrequire (\n\tgithub.com/go-chi/chi/v5 v5.0.12\n\tgolang.org/x/sys v0.20.0 // indirect\n)\n",
        )
        .unwrap();
        assert_eq!(m.package.as_deref(), Some("github.com/acme/api"));
        assert_eq!(
            names(&m, "runtime"),
            ["github.com/go-chi/chi/v5", "github.com/pkg/errors"]
        );
        assert_eq!(
            version(&m, "github.com/go-chi/chi/v5").as_deref(),
            Some("v5.0.12")
        );
    }

    #[test]
    fn names_and_requirements() {
        assert!(is_manifest("requirements-prod.txt"));
        assert!(!is_manifest("Cargo.lock"));
        assert_eq!(normalize("Web_Lib.Core"), "web-lib-core");
        assert_eq!(pep508("pkg @ https://x/y.whl"), Some(("pkg".into(), None)));
        assert_eq!(pep508("  "), None);
    }
}
