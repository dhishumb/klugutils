//! `ermine --check-config`: everything in `config.toml` and `autoconfig.toml` that Ermine
//! warns about, found without starting the browser.
//!
//! The files are read the way the shell reads them (`Config::load_toml`, `config.toml` then
//! `autoconfig.toml` into one `Config`), so the check and a real start agree. On top of the
//! load warnings it looks at the command of every binding: a binding to a command 1.0.0
//! removed, or to an unknown one, would otherwise only say so when its key is pressed.
//! Settings Ermine accepts but does not act on (`support::UNSUPPORTED`) are listed too,
//! with the reason.

use crate::command::{CommandError, CommandParser, CommandRegistry, ParserConfig};
use crate::commands::builtin_commands;
use crate::config::{Config, LoadWarning, Scope};
use crate::keys::KeySequence;
use crate::modeman::KeyMode;
use std::fmt;

/// What a finding is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The file is not valid TOML; nothing in it was applied.
    Parse,
    /// A setting, or a binding to a command, that 1.0.0 removed (`removed::REMOVED`): the
    /// text says what to use instead.
    Removed,
    UnknownSetting,
    /// A value, URL pattern or table shape that was refused.
    Invalid,
    /// A binding whose command does not exist.
    UnknownCommand,
    /// A binding with an unparsable key or for a mode that does not exist.
    BadBinding,
    /// A setting Ermine accepts for qutebrowser compatibility but ignores.
    NoEffect,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Parse => "parse error",
            Kind::Removed => "removed",
            Kind::UnknownSetting => "unknown setting",
            Kind::Invalid => "invalid value",
            Kind::UnknownCommand => "unknown command",
            Kind::BadBinding => "bad binding",
            Kind::NoEffect => "no effect",
        }
    }
}

/// One problem, in the file it was found in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub file: String,
    pub kind: Kind,
    pub text: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}: {}", self.file, self.kind.label(), self.text)
    }
}

/// The scope a config file loads into, by its name (as `Core::load_config_files` decides).
pub fn scope_of(file: &str) -> Scope {
    if file == "autoconfig.toml" {
        Scope::Auto
    } else {
        Scope::File
    }
}

/// Check config files, given as `(name, text)` in load order (`config.toml` first). Files
/// that do not exist are simply not passed.
pub fn check(files: &[(&str, &str)]) -> Vec<Finding> {
    let registry = builtin_commands();
    let mut merged = Config::new();
    let mut out = Vec::new();
    // Each file's own bindings, checked once the merged `aliases` are known.
    let mut own = Vec::new();
    for (name, text) in files {
        let finding = |kind, text: String| Finding {
            file: name.to_string(),
            kind,
            text,
        };
        match merged.load_toml_report(text, scope_of(name)) {
            Ok(warnings) => out.extend(warnings.into_iter().map(|w| {
                let (kind, text) = describe(&w);
                finding(kind, text)
            })),
            // Only a TOML syntax error stops a file (`ConfigError::Parse`).
            Err(e) => {
                out.push(finding(Kind::Parse, e.to_string().trim_end().to_string()));
                continue;
            }
        }
        let mut alone = Config::new();
        let _ = alone.load_toml(text, scope_of(name));
        for setting in crate::support::names().filter(|n| alone.is_customized(n)) {
            if let Some(w) = crate::support::warning(setting) {
                out.push(finding(Kind::NoEffect, w));
            }
        }
        own.push((name, alone));
    }
    let parser = ParserConfig {
        aliases: merged.get_aliases().into_iter().collect(),
        ..ParserConfig::default()
    };
    let remote = !merged.startup.is_empty();
    for (name, config) in own {
        for (kind, text) in binding_problems(&config, &registry, &parser) {
            let text = if kind == Kind::UnknownCommand && remote {
                format!("{text} (fine if a startup script registers it over RPC)")
            } else {
                text
            };
            out.push(Finding {
                file: name.to_string(),
                kind,
                text,
            });
        }
    }
    // File by file, each in the order it was found.
    out.sort_by_key(|f| files.iter().position(|(n, _)| *n == f.file));
    out
}

/// A load warning in the check's words.
fn describe(w: &LoadWarning) -> (Kind, String) {
    match w {
        LoadWarning::Removed(msg) => (Kind::Removed, msg.clone()),
        LoadWarning::Unknown(name) => (Kind::UnknownSetting, format!("no setting named {name}")),
        LoadWarning::Invalid(msg) => (Kind::Invalid, msg.clone()),
    }
}

/// Problems with the bindings of `config` (`[bindings.<mode>]` and `bindings.commands`):
/// unknown modes, unparsable keys, unknown commands and commands 1.0.0 removed. The shell
/// reports the removed ones at startup; unknown commands it cannot judge there, since
/// scripts register commands over RPC after the config loads.
pub fn binding_problems(
    config: &Config,
    registry: &CommandRegistry,
    parser: &ParserConfig,
) -> Vec<(Kind, String)> {
    let mut out = Vec::new();
    let commands = CommandParser::new(false, true);
    for (mode, key, command) in config.user_bindings() {
        let at = format!("[bindings.{mode}] {key:?} = {command:?}");
        if KeyMode::from_name(&mode).is_none() {
            out.push((Kind::BadBinding, format!("{at}: no mode named {mode}")));
            continue;
        }
        if let Err(e) = KeySequence::parse(&key) {
            out.push((Kind::BadBinding, format!("{at}: {e}")));
            continue;
        }
        if command.is_empty() {
            continue; // "null": the default binding is disabled.
        }
        match commands.parse_all(&command, registry, parser, true, false) {
            Ok(_) => {}
            Err(e @ CommandError::Removed { .. }) => {
                out.push((Kind::Removed, format!("{at}: {e}")));
            }
            Err(e @ CommandError::NoSuchCommand { .. }) => {
                out.push((Kind::UnknownCommand, format!("{at}: {e}")));
            }
            Err(_) => {}
        }
    }
    out
}

/// The report `ermine --check-config` prints: one line per finding, then a summary that
/// names the checked files (the ones that exist, in load order).
pub fn report(dir: &str, checked: &[&str], findings: &[Finding]) -> String {
    let mut out = String::new();
    for f in findings {
        out.push_str(&f.to_string());
        out.push('\n');
    }
    let files = if checked.is_empty() {
        format!("no config.toml or autoconfig.toml in {dir}")
    } else {
        format!("{} in {dir}", checked.join(" and "))
    };
    match findings.len() {
        0 if checked.is_empty() => out.push_str(&format!("{files}: nothing to check\n")),
        0 => out.push_str(&format!("{files}: no problems\n")),
        n => out.push_str(&format!(
            "{n} problem{} in {files}\n",
            if n == 1 { "" } else { "s" }
        )),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::removed::{self, REMOVED};

    fn kinds(findings: &[Finding]) -> Vec<Kind> {
        findings.iter().map(|f| f.kind).collect()
    }

    #[test]
    fn clean_config_has_no_findings() {
        let text = r#"
"tabs.position" = "bottom"
[panes]
ratio = 0.6
[auth.netrc]
enabled = false
[aliases]
gg2 = "scroll top"
[bindings.normal]
",t" = "pane-focus left ;; pane-zoom"
",g" = "gg2"
"<Meta-z>" = "null"
"#;
        let f = check(&[("config.toml", text), ("autoconfig.toml", "")]);
        assert!(f.is_empty(), "{f:?}");
        assert_eq!(
            report("/h", &["config.toml", "autoconfig.toml"], &f),
            "config.toml and autoconfig.toml in /h: no problems\n"
        );
        assert_eq!(
            report("/h", &[], &[]),
            "no config.toml or autoconfig.toml in /h: nothing to check\n"
        );
    }

    #[test]
    fn settings_without_effect_are_listed() {
        let text = r#"
"qt.args" = ["--foo"]
"tabs.position" = "bottom"
[[pattern]]
match = "*://example.com/*"
"content.geolocation" = true
"#;
        let f = check(&[("config.toml", text)]);
        assert_eq!(kinds(&f), vec![Kind::NoEffect, Kind::NoEffect], "{f:#?}");
        assert!(f[0].to_string().starts_with(
            "config.toml: no effect: qt.args is accepted for qutebrowser compatibility"
        ));
        assert!(f.iter().any(|f| f.text.starts_with("content.geolocation ")));
    }

    #[test]
    fn every_removed_name_is_found() {
        let mut text = String::new();
        let mut bindings = String::from("[bindings.normal]\n");
        for (i, (kind, name, _, _)) in REMOVED.iter().enumerate() {
            match kind {
                removed::Kind::Setting => text.push_str(&format!("{name:?} = 1\n")),
                removed::Kind::Command => bindings.push_str(&format!("\",{i}\" = \"{name}\"\n")),
            }
        }
        text.push_str(&bindings);
        let f = check(&[("config.toml", &text)]);
        for (kind, name, _, _) in REMOVED {
            let msg = match kind {
                removed::Kind::Setting => removed::setting(name),
                removed::Kind::Command => removed::command(name),
            }
            .unwrap();
            assert!(
                f.iter()
                    .any(|f| f.kind == Kind::Removed && f.text.ends_with(&msg)),
                "{name}: {f:#?}"
            );
        }
        assert_eq!(f.len(), REMOVED.len(), "{f:#?}");
        assert!(f.iter().all(|f| f.file == "config.toml"));
        assert!(f.iter().all(|f| f.text.contains("removed in 1.0.0")));
    }

    #[test]
    fn nested_and_pattern_spellings_are_found() {
        let text = r#"
[tabs]
layout = "tile"
[tabs.tile]
ratio = 0.5
[[pattern]]
match = "*://*.example.com/*"
"content.cookies.persist_session" = []
"#;
        let f = check(&[("config.toml", text)]);
        assert_eq!(
            kinds(&f),
            vec![Kind::Removed, Kind::Removed, Kind::Removed],
            "{f:#?}"
        );
        assert!(
            f.iter()
                .any(|f| f.text == "tabs.tile.ratio was removed in 1.0.0; use panes.ratio")
        );
        assert!(
            f.iter()
                .any(|f| f.text.starts_with("tabs.layout was removed in 1.0.0"))
        );
        assert!(
            f.iter().any(|f| f
                .text
                .starts_with("content.cookies.persist_session was removed")),
            "{f:#?}"
        );
        assert_eq!(
            f[0].to_string(),
            format!("config.toml: removed: {}", f[0].text)
        );
    }

    #[test]
    fn unknown_invalid_and_parse_errors() {
        let config = r#"
nope = 1
"tabs.position" = "left"
"tabs.show" = "sometimes"
"panes.ratio" = 2.0
[[pattern]]
match = "bad pattern"
"content.images" = false
"#;
        let f = check(&[("config.toml", config), ("autoconfig.toml", "x = [")]);
        assert_eq!(
            kinds(&f),
            vec![
                Kind::UnknownSetting,
                Kind::Invalid,
                Kind::Invalid,
                Kind::Invalid,
                Kind::Invalid,
                Kind::Parse
            ],
            "{f:#?}"
        );
        assert!(
            f.iter().any(|f| f.text.contains("vertical tab bars")),
            "{f:#?}"
        );
        assert_eq!(
            f[0].to_string(),
            "config.toml: unknown setting: no setting named nope"
        );
        assert_eq!(f[5].file, "autoconfig.toml");
        let r = report("/h", &["config.toml", "autoconfig.toml"], &f);
        assert!(
            r.ends_with("6 problems in config.toml and autoconfig.toml in /h\n"),
            "{r}"
        );
    }

    #[test]
    fn bindings() {
        let config = r#"
startup = ["my-script"]
[aliases]
tz = "tile-zoom"
[bindings.normal]
",a" = "no-such-command"
",b" = "pane-new ;; tile-focus left"
",c" = "tz"
"<Hyper-x>" = "reload"
[bindings.nomode]
",d" = "reload"
"#;
        let f = check(&[("config.toml", config)]);
        let texts: Vec<_> = f.iter().map(|f| (f.kind, f.text.as_str())).collect();
        assert_eq!(f.len(), 5, "{texts:#?}");
        assert!(texts.iter().any(|(k, t)| *k == Kind::UnknownCommand
            && t.contains("no-such-command: no such command")
            && t.contains("startup script")));
        // A removed command is not "fine if a startup script registers it".
        assert!(texts.iter().any(|(k, t)| *k == Kind::Removed
            && t.contains("\",b\"")
            && t.ends_with("tile-focus was removed in 1.0.0; use pane-focus")));
        // Aliases resolve the way the command line resolves them.
        assert!(texts.iter().any(|(k, t)| *k == Kind::Removed
            && t.contains("\",c\"")
            && t.ends_with("tile-zoom was removed in 1.0.0; use pane-promote")));
        assert!(texts.iter().any(|(k, t)| *k == Kind::BadBinding && t.contains("Could not parse \"<Hyper-x>\"")), "{texts:#?}");
        assert!(
            texts
                .iter()
                .any(|(k, t)| *k == Kind::BadBinding && t.contains("no mode named nomode"))
        );
    }

    #[test]
    fn autoconfig_bindings_are_reported_against_autoconfig() {
        let f = check(&[
            ("config.toml", "[bindings.normal]\n\",a\" = \"reload\"\n"),
            (
                "autoconfig.toml",
                "[bindings.normal]\n\",b\" = \"tile-count\"\n",
            ),
        ]);
        assert_eq!(f.len(), 1, "{f:#?}");
        assert_eq!(f[0].file, "autoconfig.toml");
        assert_eq!(f[0].kind, Kind::Removed);
        assert!(
            f[0].text
                .contains("tile-count was removed in 1.0.0: remove the binding")
        );
    }
}
