//! Turns a command line into invocations the shell can execute.
//!
//! Port of the parse/replace/dispatch flow in qutebrowser's `CommandRunner.run`. The shell
//! executes each `Invocation` by name; nothing here touches the engine.

use crate::command::{
    CommandError, CommandParser, CommandRegistry, ParsedArgs, ParserConfig, replace_variables,
};
use crate::modeman::KeyMode;

/// A fully parsed, variable-expanded command ready to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub name: String,
    pub args: ParsedArgs,
    pub count: Option<usize>,
    /// The raw split arguments (after variable replacement), for commands that want them.
    pub raw_args: Vec<String>,
}

/// Parse `text` into invocations. Returns `Err` if the line itself is invalid (unknown
/// command, empty); per-command problems (bad arguments, wrong mode) are returned inline so
/// earlier commands in a `;;` chain still run, like qutebrowser.
pub fn run(
    text: &str,
    count: Option<usize>,
    registry: &CommandRegistry,
    config: &ParserConfig,
    mode: KeyMode,
    mut resolve_var: impl FnMut(&str) -> Result<String, String>,
) -> Result<Vec<Result<Invocation, CommandError>>, CommandError> {
    let parser = CommandParser::new(false, true);
    let results = parser.parse_all(text, registry, config, true, false)?;
    let mut out = Vec::with_capacity(results.len());
    for r in results {
        let spec = registry
            .get(&r.name)
            .expect("parse_all only returns known commands");
        out.push((|| {
            spec.validate_mode(mode)?;
            let raw_args = if spec.no_replace_variables {
                r.args.clone()
            } else {
                replace_variables(&r.args, &mut resolve_var)?
            };
            let args = spec.parse_args(&raw_args)?;
            Ok(Invocation {
                name: r.name.clone(),
                args,
                count,
                raw_args,
            })
        })());
    }
    Ok(out)
}

/// Commands that must not be recorded as "last command" (`:cmd-repeat-last`) or in macros.
pub fn records_last_command(names: &[&str]) -> bool {
    !names
        .iter()
        .any(|n| matches!(*n, "repeat-command" | "cmd-repeat-last"))
}

pub fn records_macro(names: &[&str]) -> bool {
    !names.iter().any(|n| {
        matches!(
            *n,
            "macro-record" | "macro-run" | "set-cmd-text" | "cmd-set-text"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_commands;

    fn resolve(name: &str) -> Result<String, String> {
        Ok(match name {
            "url" => "https://example.com/a?b=c".into(),
            "url:host" => "example.com".into(),
            "title" => "Example".into(),
            _ => return Err(format!("no {name}")),
        })
    }

    #[test]
    fn open_with_variables_and_count() {
        let reg = builtin_commands();
        let cfg = ParserConfig::default();
        let out = run(
            "open -t {url:host}/x",
            Some(3),
            &reg,
            &cfg,
            KeyMode::Normal,
            resolve,
        )
        .unwrap();
        let inv = out[0].as_ref().unwrap();
        assert_eq!(inv.name, "open");
        assert!(inv.args.flag("tab"));
        assert_eq!(inv.args.pos(0), Some("example.com/x"));
        assert_eq!(inv.count, Some(3));
    }

    #[test]
    fn chain_reports_per_command_errors() {
        let reg = builtin_commands();
        let cfg = ParserConfig::default();
        let out = run(
            "scroll down ;; command-accept ;; back",
            None,
            &reg,
            &cfg,
            KeyMode::Normal,
            resolve,
        )
        .unwrap();
        assert!(out[0].is_ok());
        assert!(matches!(out[1], Err(CommandError::Prerequisites(_))));
        assert!(out[2].is_ok());
        assert!(matches!(
            run("nope", None, &reg, &cfg, KeyMode::Normal, resolve),
            Err(CommandError::NoSuchCommand { .. })
        ));
        // A command 1.0.0 removed says what to use instead, also later in a chain.
        for line in ["tile-focus left", "pane-new ;; tile-focus left"] {
            let err = run(line, None, &reg, &cfg, KeyMode::Normal, resolve).unwrap_err();
            assert!(
                matches!(&err, CommandError::Removed { name, .. } if name == "tile-focus"),
                "{line}: {err:?}"
            );
            assert_eq!(
                err.to_string(),
                "tile-focus was removed in 1.0.0; use pane-focus"
            );
        }
    }

    #[test]
    fn spawn_keeps_variables_verbatim() {
        let reg = builtin_commands();
        let cfg = ParserConfig::default();
        let out = run(
            "spawn --userscript foo {url}",
            None,
            &reg,
            &cfg,
            KeyMode::Normal,
            resolve,
        )
        .unwrap();
        let inv = out[0].as_ref().unwrap();
        assert_eq!(inv.raw_args, ["--userscript", "foo {url}"]);
    }

    #[test]
    fn aliases_apply() {
        let reg = builtin_commands();
        let mut cfg = ParserConfig::default();
        cfg.aliases.insert("w".into(), "session-save".into());
        let out = run("w", None, &reg, &cfg, KeyMode::Normal, resolve).unwrap();
        assert_eq!(out[0].as_ref().unwrap().name, "session-save");
    }
}
