//! The packages a project names as its own, so a call's profile counts
//! their code as the app's without `profile_own_packages`.
//!
//! Own means: the project folder (the agent knows it), plus what the
//! project's manifests say is built from a folder rather than installed
//! from an index:
//!
//! - `pyproject.toml`: `[tool.uv.sources]` entries with `path`,
//!   `editable` or `workspace = true` (inline, or as
//!   `[tool.uv.sources.NAME]`); `[tool.uv.workspace] members`; Poetry
//!   dependencies with a `path`; `[project] dependencies` written
//!   `name @ file:...`.
//! - `uv.lock`: packages whose `source` is `editable`, `path`,
//!   `directory` or `virtual`.
//! - `package.json`: dependencies whose version is `file:`, `link:`,
//!   `workspace:` or `portal:`; the `workspaces` folders' package names.
//!
//! A path that names a built archive (`dist/x-0.1.0-….whl`, `.tar.gz`) is
//! not the project's code and does not count.
//!
//! Only those files are read, each when it is a regular file under
//! [`MAX_FILE`] bytes; never `.env` or any other file. At most
//! [`MAX_MEMBERS`] workspace folders are looked at and [`MAX_NAMES`] names
//! kept. Python names are written as their import name (`cfaas-engine` →
//! `cfaas_engine`), which is what frames carry; and since a distribution
//! may import under another name (`node-agent-executor` is
//! `agent_executor`), the packages a Python path source's folder holds
//! (`src/NAME/__init__.py` or `NAME/__init__.py`) count too: that folder's
//! entries are listed, no file in it is read.

use std::path::{Path, PathBuf};

/// The most names kept.
pub const MAX_NAMES: usize = 200;
/// The largest manifest read.
pub const MAX_FILE: u64 = 512 * 1024;
/// The most workspace folders looked at (and Python source folders listed).
pub const MAX_MEMBERS: usize = 64;
/// The most packages taken from one source folder.
const MAX_PER_FOLDER: usize = 16;

/// The packages the project at `root` names as its own, sorted, each once.
pub fn own_packages(root: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let mut members = Vec::new();
    let mut folders = Vec::new();
    if let Some(t) = read(root, "pyproject.toml") {
        let (n, m, f) = from_pyproject(&t);
        names.extend(n);
        members.extend(m);
        folders.extend(f);
    }
    if let Some(t) = read(root, "uv.lock") {
        let (n, f) = from_uv_lock(&t);
        names.extend(n);
        folders.extend(f);
    }
    folders.sort();
    folders.dedup();
    for f in folders.iter().take(MAX_MEMBERS) {
        names.extend(python_packages(&root.join(f)));
    }
    if let Some(t) = read(root, "package.json") {
        let (n, m) = from_package_json(&t);
        names.extend(n);
        members.extend(m);
    }
    for dir in member_dirs(root, &members) {
        if let Some(t) = read(&dir, "pyproject.toml")
            && let Some(n) = section_value(&t, "project", "name")
        {
            names.push(python_name(&n));
        }
        if let Some(t) = read(&dir, "package.json")
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&t)
            && let Some(n) = v.get("name").and_then(|n| n.as_str())
        {
            names.push(n.to_string());
        }
    }
    names.retain(|n| !n.is_empty() && n.len() <= 214);
    names.sort();
    names.dedup();
    names.truncate(MAX_NAMES);
    names
}

/// `dir/name` as text, when it is a regular file small enough.
fn read(dir: &Path, name: &str) -> Option<String> {
    let p = dir.join(name);
    let meta = std::fs::symlink_metadata(&p).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    std::fs::read_to_string(p).ok()
}

/// A distribution name as Python imports it: `Cfaas-Engine` →
/// `cfaas_engine`.
pub fn python_name(n: &str) -> String {
    n.trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c == '-' || c == '.' { '_' } else { c })
        .collect()
}

/// A TOML line's key (`name`, `"name"`, `'name'`) and value text.
fn key_value(line: &str) -> Option<(String, &str)> {
    let (k, v) = line.split_once('=')?;
    let k = k.trim().trim_matches(['"', '\'']).to_string();
    (!k.is_empty() && !k.contains(' ')).then_some((k, v.trim()))
}

/// The quoted strings in `text` (`["a", 'b/*']` → `a`, `b/*`).
fn strings(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut quote = None;
    let mut cur = String::new();
    for c in text.chars() {
        match quote {
            Some(q) if c == q => {
                out.push(std::mem::take(&mut cur));
                quote = None;
            }
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None => {}
        }
    }
    out
}

/// Whether a source path names a built archive, not a folder.
fn archive(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    [".whl", ".tar.gz", ".tgz", ".zip", ".egg", ".tar.bz2"]
        .iter()
        .any(|x| p.ends_with(x))
}

/// The folder an inline table's `path`, `editable` or `directory` names.
fn source_folder(v: &str) -> Option<String> {
    let inner = v.trim().trim_start_matches('{').trim_end_matches('}');
    inner.split(',').find_map(|kv| {
        let (k, val) = kv.split_once('=')?;
        matches!(k.trim(), "path" | "editable" | "directory")
            .then(|| strings(val).into_iter().next())
            .flatten()
    })
}

/// The packages a Python source folder holds: `src/NAME/__init__.py` or
/// `NAME/__init__.py` (not tests, docs or examples). Its entries are
/// listed; nothing in it is read.
fn python_packages(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for base in [dir.join("src"), dir.to_path_buf()] {
        let Ok(rd) = std::fs::read_dir(&base) else {
            continue;
        };
        for e in rd.flatten().take(256) {
            if out.len() >= MAX_PER_FOLDER {
                return out;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let ident = !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if ident
                && !matches!(
                    name.as_str(),
                    "src" | "tests" | "test" | "docs" | "examples" | "benchmarks"
                )
                && e.file_type().is_ok_and(|t| t.is_dir())
                && std::fs::symlink_metadata(e.path().join("__init__.py"))
                    .is_ok_and(|m| m.is_file())
            {
                out.push(name);
            }
        }
    }
    out
}

/// Whether an inline table (`{ path = "../x", editable = true }`) names a
/// local source (a folder: a built archive does not count).
fn local_source(v: &str) -> bool {
    if source_folder(v).is_some_and(|p| archive(&p)) {
        return false;
    }
    let inner = v.trim().trim_start_matches('{').trim_end_matches('}');
    inner.split(',').any(|kv| {
        let Some((k, val)) = kv.split_once('=') else {
            return false;
        };
        let (k, val) = (k.trim(), val.trim());
        matches!(k, "path" | "editable" | "directory" | "virtual")
            || (k == "workspace" && val == "true")
    })
}

/// Lines of a TOML text, an array that spans lines joined into one.
fn logical_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut open: Option<String> = None;
    for raw in text.lines() {
        let line = raw.split(" #").next().unwrap_or(raw).trim();
        if let Some(acc) = &mut open {
            acc.push(' ');
            acc.push_str(line);
            if line.contains(']') {
                out.push(open.take().unwrap_or_default());
            }
            continue;
        }
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !line.starts_with('[')
            && let Some((_, v)) = line.split_once('=')
            && v.trim().starts_with('[')
            && !v.contains(']')
        {
            open = Some(line.to_string());
            continue;
        }
        out.push(line.to_string());
    }
    out.extend(open);
    out
}

/// The value of `key` in `[section]`, unquoted.
fn section_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut here = false;
    for l in logical_lines(text) {
        if l.starts_with('[') {
            here = l.trim_matches(['[', ']']).trim() == section;
            continue;
        }
        if here
            && let Some((k, v)) = key_value(&l)
            && k == key
        {
            return strings(v).into_iter().next();
        }
    }
    None
}

/// From `pyproject.toml`: the packages named as local, the workspace
/// member globs, and the local sources' folders.
fn from_pyproject(text: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut names = Vec::new();
    let mut members = Vec::new();
    let mut folders = Vec::new();
    let mut section = String::new();
    // `[tool.uv.sources.NAME]` (or Poetry's dependency table) as a table.
    let mut table_name: Option<String> = None;
    for l in logical_lines(text) {
        if l.starts_with('[') {
            section = l.trim_matches(['[', ']']).trim().to_string();
            table_name = section
                .strip_prefix("tool.uv.sources.")
                .map(|n| n.trim_matches(['"', '\'']).to_string());
            continue;
        }
        let Some((k, v)) = key_value(&l) else {
            continue;
        };
        if let Some(n) = &table_name {
            let folder = matches!(k.as_str(), "path" | "editable" | "directory")
                .then(|| strings(v).into_iter().next())
                .flatten();
            if folder.as_deref().is_some_and(archive) {
                continue;
            }
            if folder.is_some() || (k == "workspace" && v == "true") {
                names.push(python_name(n));
            }
            folders.extend(folder);
            continue;
        }
        let poetry_deps = section.starts_with("tool.poetry.")
            && (section.ends_with("dependencies") || section.ends_with("dev-dependencies"));
        if (section == "tool.uv.sources" || poetry_deps) && local_source(v) {
            names.push(python_name(&k));
            folders.extend(source_folder(v));
        } else if section == "tool.uv.workspace" && k == "members" {
            members.extend(strings(v));
        } else if section == "project" && k == "dependencies" {
            for d in strings(v) {
                if let Some((n, src)) = d.split_once('@')
                    && src.trim().starts_with("file:")
                {
                    let n = n.split(['[', ' ', ';']).next().unwrap_or("");
                    names.push(python_name(n));
                }
            }
        }
    }
    (names, members, folders)
}

/// From `uv.lock`: packages built from a folder, and those folders.
fn from_uv_lock(text: &str) -> (Vec<String>, Vec<String>) {
    let mut names = Vec::new();
    let mut folders = Vec::new();
    let mut name: Option<String> = None;
    let mut in_package = false;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            in_package = l == "[[package]]";
            name = None;
            continue;
        }
        if !in_package {
            continue;
        }
        let Some((k, v)) = key_value(l) else {
            continue;
        };
        match k.as_str() {
            "name" => name = strings(v).into_iter().next(),
            "source" if local_source(v) => {
                if let Some(n) = name.take() {
                    names.push(python_name(&n));
                    folders.extend(source_folder(v));
                }
            }
            _ => {}
        }
    }
    (names, folders)
}

/// From `package.json`: dependencies from a folder, and the workspace
/// folder globs.
fn from_package_json(text: &str) -> (Vec<String>, Vec<String>) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return (Vec::new(), Vec::new());
    };
    let mut names = Vec::new();
    for field in [
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
    ] {
        if let Some(m) = v.get(field).and_then(|m| m.as_object()) {
            for (n, ver) in m {
                let ver = ver.as_str().unwrap_or("");
                if ["file:", "link:", "workspace:", "portal:"]
                    .iter()
                    .any(|p| ver.starts_with(p))
                {
                    names.push(n.clone());
                }
            }
        }
    }
    let ws = v.get("workspaces");
    let list = ws.and_then(|w| w.as_array()).or_else(|| {
        ws.and_then(|w| w.get("packages"))
            .and_then(|p| p.as_array())
    });
    let members = list
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    (names, members)
}

/// The folders workspace globs name inside `root`: `packages/*` (one
/// level) or a folder. Nothing outside `root`, at most [`MAX_MEMBERS`].
fn member_dirs(root: &Path, globs: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for g in globs {
        if out.len() >= MAX_MEMBERS {
            break;
        }
        if g.starts_with('/') || g.split('/').any(|p| p == "..") || g.starts_with('!') {
            continue;
        }
        match g.strip_suffix("/*").or_else(|| g.strip_suffix("/**")) {
            Some(dir) if !dir.contains('*') => {
                let Ok(rd) = std::fs::read_dir(root.join(dir)) else {
                    continue;
                };
                for e in rd.flatten().take(MAX_MEMBERS) {
                    if e.file_type().is_ok_and(|t| t.is_dir()) && out.len() < MAX_MEMBERS {
                        out.push(e.path());
                    }
                }
            }
            None if !g.contains('*') => out.push(root.join(g)),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("earwig-own-deps-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn file(d: &Dir, name: &str, text: &str) {
        let p = d.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// Reported 2026-12-21: with `profile_own_packages` empty, a package
    /// the project depends on by path (an editable engine beside it) is
    /// the app's code.
    #[test]
    fn own_packages_come_from_pyproject_path_deps() {
        let d = dir("py");
        file(
            &d,
            "pyproject.toml",
            r#"[project]
name = "flowsmith-api"
dependencies = [
    "boto3>=1.34",
    "local-tools @ file:///work/local-tools",
    "cfaas-engine",
]

[tool.uv.sources]
cfaas-engine = { path = "../cfaas-engine", editable = true }
shared_models = { workspace = true }
requests = { git = "https://example.invalid/requests" }

[tool.uv.sources."step-kit"]
path = "../step-kit"

[tool.uv.workspace]
members = ["packages/*"]
"#,
        );
        file(
            &d,
            "packages/models/pyproject.toml",
            "[project]\nname = \"Shared.Models\"\n",
        );
        file(
            &d,
            "uv.lock",
            r#"version = 1

[[package]]
name = "boto3"
version = "1.35.0"
source = { registry = "https://pypi.org/simple" }

[[package]]
name = "node-runtime"
version = "0.1.0"
source = { editable = "../node-runtime" }
"#,
        );
        // Never read.
        file(&d, ".env", "SECRET_NAME_PACKAGE=leak\n");
        let own = own_packages(&d.0);
        assert_eq!(
            own,
            [
                "cfaas_engine",
                "local_tools",
                "node_runtime",
                "shared_models",
                "step_kit"
            ]
        );
    }

    /// Reported 2026-12-21 on the real app: its flow's node libraries
    /// are path sources installed non-editable from `libs/`, and import
    /// under other names than their distributions' (`node-agent-executor`
    /// is `agent_executor`), so their frames did not count as the app's.
    /// A prebuilt wheel named by path is not the project's code.
    #[test]
    fn a_path_source_counts_by_the_packages_its_folder_holds() {
        let d = dir("libs");
        file(
            &d,
            "pyproject.toml",
            r#"[project]
name = "apiserver"
dependencies = ["cfaas-engine", "node-agent-executor", "node-flowresponse", "pybars-rs"]

[tool.uv.sources]
pybars-rs = { path = "../../rust/pybars3/dist/pybars_rs-0.1.0-cp310-abi3-macosx_11_0_arm64.whl" }
cfaas-engine = { path = "libs/cfaas-engine", editable = false }
node-agent-executor = { path = "libs/node-agent-executor", editable = false }
node-flowresponse = { path = "libs/node-flowresponse", editable = false }
"#,
        );
        file(&d, "libs/cfaas-engine/src/cfaas_engine/__init__.py", "");
        file(
            &d,
            "libs/node-agent-executor/src/agent_executor/__init__.py",
            "",
        );
        // A flat layout, its tests beside it (not the app's package).
        file(&d, "libs/node-flowresponse/flowresponse/__init__.py", "");
        file(&d, "libs/node-flowresponse/tests/__init__.py", "");
        file(
            &d,
            "uv.lock",
            r#"version = 1

[[package]]
name = "node-tools-node"
version = "0.2.0"
source = { directory = "libs/node-tools-node" }

[[package]]
name = "pybars-rs"
version = "0.1.0"
source = { path = "../../rust/pybars3/dist/pybars_rs-0.1.0-cp310-abi3-macosx_11_0_arm64.whl" }
"#,
        );
        file(&d, "libs/node-tools-node/src/tools_node/__init__.py", "");
        assert_eq!(
            own_packages(&d.0),
            [
                "agent_executor",
                "cfaas_engine",
                "flowresponse",
                "node_agent_executor",
                "node_flowresponse",
                "node_tools_node",
                "tools_node",
            ]
        );
    }

    #[test]
    fn own_packages_come_from_package_json_folders_and_workspaces() {
        let d = dir("node");
        file(
            &d,
            "package.json",
            r#"{"name": "api", "workspaces": ["libs/*"],
                "dependencies": {"express": "^4", "@acme/steps": "file:../steps",
                                 "@acme/util": "workspace:*"}}"#,
        );
        file(&d, "libs/flows/package.json", r#"{"name": "@acme/flows"}"#);
        assert_eq!(
            own_packages(&d.0),
            ["@acme/flows", "@acme/steps", "@acme/util"]
        );
    }

    #[test]
    fn nothing_local_or_nothing_readable_is_nothing() {
        let d = dir("none");
        assert!(own_packages(&d.0).is_empty());
        file(
            &d,
            "pyproject.toml",
            "[project]\nname = \"x\"\ndependencies = [\"flask\"]\n",
        );
        assert!(own_packages(&d.0).is_empty());
        // Too big: not read.
        let big = format!(
            "[tool.uv.sources]\nmine = {{ path = \"../mine\" }}\n#{}\n",
            "x".repeat(MAX_FILE as usize)
        );
        file(&d, "pyproject.toml", &big);
        assert!(own_packages(&d.0).is_empty());
        // A missing folder is nothing too.
        assert!(own_packages(&d.0.join("gone")).is_empty());
    }

    #[test]
    fn workspace_globs_stay_inside_the_project_and_are_bounded() {
        let d = dir("ws");
        let many: Vec<String> = (0..MAX_MEMBERS + 10).map(|i| format!("\"m{i}\"")).collect();
        file(
            &d,
            "pyproject.toml",
            &format!(
                "[tool.uv.workspace]\nmembers = [\"../outside\", \"/abs\", {}]\n",
                many.join(", ")
            ),
        );
        for i in 0..MAX_MEMBERS + 10 {
            file(
                &d,
                &format!("m{i}/pyproject.toml"),
                &format!("[project]\nname = \"m{i}\"\n"),
            );
        }
        let own = own_packages(&d.0);
        assert_eq!(own.len(), MAX_MEMBERS);
    }
}
