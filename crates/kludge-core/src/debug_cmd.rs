//! `kludge debug vscode [dir]` - a project's `.vscode/launch.json` as
//! `[[launch]]` TOML for the `debug` document (`kludge config edit
//! debug`), the configurations it leaves out as `#` comments. The
//! conversion is `kludge_dap::vscode`, the same the editor's `F5` picker
//! runs; this prints it so a user can paste and edit. Reads only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use color_eyre::eyre::eyre;
use kludge_dap::{LaunchConfig, LaunchRequest};
use serde::Serialize;

/// Run `kludge debug <args>`.
pub fn run(args: &[String]) -> color_eyre::Result<()> {
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") | Some("help") => {
            print_help();
            Ok(())
        }
        Some("vscode") => {
            let dir = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let text = vscode_text(&dir).map_err(|e| eyre!("debug vscode: {e}"))?;
            print!("{text}");
            Ok(())
        }
        Some(other) => {
            print_help();
            Err(eyre!("debug: unknown subcommand `{other}` - see above"))
        }
    }
}

fn print_help() {
    eprintln!(
        "kludge debug vscode [dir]   Print <dir>/.vscode/launch.json (default: .) as [[launch]]\n\
         \x20                           TOML for the `debug` document (kludge config edit debug)."
    );
}

/// One `[[launch]]` entry as printed: the document's field order, maps
/// sorted, empty optional fields left out.
#[derive(Serialize)]
struct Printed<'a> {
    name: &'a str,
    adapter: &'a str,
    /// Written for an attach only (`launch` is the default).
    #[serde(skip_serializing_if = "LaunchRequest::is_launch")]
    request: LaunchRequest,
    /// An attach has none: left out then (a launch keeps `program = ""`).
    #[serde(skip_serializing_if = "Option::is_none")]
    program: Option<&'a str>,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    args: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pre_launch: Option<&'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    env: BTreeMap<&'a str, &'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    extra: BTreeMap<&'a str, &'a toml::Value>,
}

#[derive(Serialize)]
struct Doc<'a> {
    launch: [Printed<'a>; 1],
}

fn launch_toml(c: &LaunchConfig) -> Result<String, String> {
    let printed = Printed {
        name: &c.name,
        adapter: &c.adapter,
        request: c.request,
        program: (c.request.is_launch() || !c.program.is_empty()).then_some(c.program.as_str()),
        args: &c.args,
        cwd: c.cwd.as_deref(),
        pre_launch: c.pre_launch.as_deref(),
        env: c
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect(),
        extra: c.extra.iter().map(|(k, v)| (k.as_str(), v)).collect(),
    };
    toml::to_string(&Doc { launch: [printed] }).map_err(|e| format!("{}: {e}", c.name))
}

/// `<dir>/.vscode/launch.json` as `[[launch]]` TOML: a header, a `#`
/// line per skipped configuration, then each entry with its notes (and,
/// for debugpy, where its adapter is) as comments above it. `Err` when
/// the file is missing or does not parse.
pub fn vscode_text(dir: &Path) -> Result<String, String> {
    let root = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let file = root.join(".vscode").join("launch.json");
    let imported = kludge_dap::vscode::import_launch_json(&root)
        .map_err(|e| format!("{}: {e}", file.display()))?
        .ok_or_else(|| format!("no {}", file.display()))?;
    let mut out = format!(
        "# From {} - paste into the `debug` document (kludge config edit debug).\n",
        file.display()
    );
    for (name, why) in &imported.skipped {
        out.push_str(&format!("# skipped {name:?}: {why}\n"));
    }
    for c in &imported.configs {
        out.push('\n');
        for (_, note) in imported.notes.iter().filter(|(n, _)| *n == c.name) {
            out.push_str(&format!("# {note}\n"));
        }
        if c.adapter == "debugpy" {
            out.push_str(&format!("# debugpy: {}\n", kludge_dap::debugpy_note(c)));
        }
        out.push_str(&launch_toml(c)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vscode_text_prints_launch_toml() {
        let dir = std::env::temp_dir().join(format!("kludge-debug-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(vscode_text(&dir).unwrap_err().starts_with("no "));
        std::fs::create_dir_all(dir.join(".vscode")).unwrap();
        std::fs::write(
            dir.join(".vscode/launch.json"),
            r#"{
                // comments are fine
                "configurations": [
                    { "name": "py", "type": "debugpy", "request": "launch", "program": "${file}",
                      "python": "/usr/bin/python3", "args": ["-v", "x y"], "justMyCode": false,
                      "env": { "A": "1" }, "preLaunchTask": "build" },
                    { "name": "rust", "type": "lldb", "request": "launch",
                      "cargo": { "args": ["build", "--bin", "x"] },
                      "sourceMap": { "/rustc/abc": "/src" },
                      "initCommands": ["settings set target.x 1"] },
                    { "name": "node", "type": "node", "request": "launch", "program": "${workspaceFolder}/index.js",
                      "skipFiles": ["<node_internals>/**"], "timeout": 2.5, "port": 9229 },
                    { "name": "att", "type": "debugpy", "request": "attach",
                      "connect": { "host": "localhost", "port": 5678 } },
                    { "name": "pick", "type": "debugpy", "request": "attach",
                      "processId": "${command:pickProcess}" },
                ]
            }"#,
        )
        .unwrap();
        let text = vscode_text(&dir).unwrap();
        // The skipped one is a comment, and so is a note.
        let skipped = text
            .lines()
            .find(|l| l.contains("\"pick\""))
            .expect("skipped line");
        assert!(
            skipped.starts_with("# skipped") && skipped.contains("pickProcess"),
            "{text}"
        );
        // The attach entry says so (and has no program); a launch entry
        // has no `request` line.
        assert_eq!(text.matches("request = \"attach\"").count(), 1, "{text}");
        assert_eq!(text.matches("request =").count(), 1, "{text}");
        let att = &text[text.find("name = \"att\"").unwrap()..];
        assert!(!att.contains("program"), "{text}");
        assert!(
            text.lines()
                .any(|l| l.starts_with('#') && l.contains("preLaunchTask")),
            "{text}"
        );
        // The Python entry says where its adapter comes from.
        assert!(text.lines().any(|l| l.starts_with("# debugpy: ")), "{text}");
        // Round trip: the printed TOML parses to the converted configs.
        let parsed =
            kludge_dap::DebugConfig::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        let root = std::fs::canonicalize(&dir).unwrap();
        let want = kludge_dap::vscode::import_launch_json(&root)
            .unwrap()
            .unwrap()
            .configs;
        assert_eq!(parsed.launch.len(), 4, "{text}");
        for (got, want) in parsed.launch.iter().zip(&want) {
            assert_eq!(got.name, want.name);
            assert_eq!(got.adapter, want.adapter);
            assert_eq!(got.request, want.request);
            assert_eq!(got.program, want.program);
            assert_eq!(got.args, want.args);
            assert_eq!(got.cwd, want.cwd);
            assert_eq!(got.env, want.env);
            assert_eq!(got.pre_launch, want.pre_launch);
            assert_eq!(got.extra, want.extra, "{text}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
