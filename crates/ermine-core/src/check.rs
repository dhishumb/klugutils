//! `ermine --check-config`: everything in `config.toml` and `autoconfig.toml` that Ermine
//! warns about, or that stops working in 1.0.0, found without starting the browser.
//!
//! The files are read the way the shell reads them (`Config::load_toml`, `config.toml` then
//! `autoconfig.toml` into one `Config`), so the check and a real start agree. On top of the
//! load warnings it looks at the command of every binding: a deprecated `tile-*` command
//! warns only when the key is pressed, and an unknown one only says so then.

use crate::command::{CommandError, CommandParser, CommandRegistry, ParserConfig};
use crate::commands::builtin_commands;
use crate::config::{Config, LoadWarning, Scope, command_deprecation};
use crate::keys::KeySequence;
use crate::modeman::KeyMode;
use std::fmt;

/// What a finding is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The file is not valid TOML; nothing in it was applied.
    Parse,
    /// A renamed setting, or a binding to a renamed command: works until 1.0.0.
    Deprecated,
    /// A setting from an older model: ignored now, unknown in 1.0.0.
    Retired,
    UnknownSetting,
    /// A value, URL pattern or table shape that was refused.
    Invalid,
    /// A binding whose command does not exist.
    UnknownCommand,
    /// A binding with an unparsable key or for a mode that does not exist.
    BadBinding,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Parse => "parse error",
            Kind::Deprecated => "deprecated",
            Kind::Retired => "retired",
            Kind::UnknownSetting => "unknown setting",
            Kind::Invalid => "invalid value",
            Kind::UnknownCommand => "unknown command",
            Kind::BadBinding => "bad binding",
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

/// A load warning in the check's words: deprecated and retired names say that 1.0.0 removes
/// them and what to write instead.
fn describe(w: &LoadWarning) -> (Kind, String) {
    match w {
        LoadWarning::Deprecated { old, new } => (
            Kind::Deprecated,
            format!("{old} is now {new} ({old} is removed in 1.0.0)"),
        ),
        LoadWarning::Retired(why) => (Kind::Retired, format!("{why}; removed in 1.0.0")),
        LoadWarning::Unknown(name) => (Kind::UnknownSetting, format!("no setting named {name}")),
        LoadWarning::Invalid(msg) => (Kind::Invalid, msg.clone()),
    }
}

/// Problems with the bindings of `config` (`[bindings.<mode>]` and `bindings.commands`):
/// unknown modes, unparsable keys, unknown commands and deprecated `tile-*` commands. The
/// shell reports the deprecated ones at startup; unknown commands it cannot judge there,
/// since scripts register commands over RPC after the config loads.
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
            Ok(parsed) => {
                for p in parsed {
                    let Some((new, _)) = command_deprecation(&p.name) else {
                        continue;
                    };
                    let text = if new.is_empty() {
                        format!(
                            "{at}: {} does nothing; remove the binding ({} is removed in 1.0.0)",
                            p.name, p.name
                        )
                    } else {
                        format!(
                            "{at}: {} is now {new} ({} is removed in 1.0.0)",
                            p.name, p.name
                        )
                    };
                    out.push((Kind::Deprecated, text));
                }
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
    use crate::config::{DEPRECATED, DEPRECATED_COMMANDS, RETIRED};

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
    fn every_deprecated_and_retired_name_is_found() {
        let mut text = String::new();
        for (old, new) in DEPRECATED {
            let value = crate::config::to_toml(&crate::settings::default_value(new).unwrap());
            text.push_str(&format!("{old:?} = {value}\n"));
        }
        for (name, _) in RETIRED {
            text.push_str(&format!("{name:?} = 1\n"));
        }
        text.push_str("[bindings.normal]\n");
        for (i, (old, _)) in DEPRECATED_COMMANDS.iter().enumerate() {
            text.push_str(&format!("\",{i}\" = \"{old}\"\n"));
        }
        let f = check(&[("config.toml", &text)]);
        for (old, new) in DEPRECATED {
            assert!(
                f.iter().any(|f| f.kind == Kind::Deprecated
                    && f.text.starts_with(&format!("{old} is now {new} ("))
                    && f.text.contains("removed in 1.0.0")),
                "{old}: {f:#?}"
            );
        }
        for (name, why) in RETIRED {
            assert!(
                f.iter()
                    .any(|f| f.kind == Kind::Retired && f.text.starts_with(why)),
                "{name}: {f:#?}"
            );
        }
        for (old, new) in DEPRECATED_COMMANDS {
            assert!(
                f.iter().any(|f| f.kind == Kind::Deprecated
                    && f.text.contains(&format!("= \"{old}\": {old} "))
                    && f.text.contains(new)
                    && f.text.contains("removed in 1.0.0")),
                "{old}: {f:#?}"
            );
        }
        let expected = DEPRECATED.len() + RETIRED.len() + DEPRECATED_COMMANDS.len();
        assert_eq!(f.len(), expected, "{f:#?}");
        assert!(f.iter().all(|f| f.file == "config.toml"));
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
        let mut k = kinds(&f);
        k.sort_by_key(|k| k.label());
        assert_eq!(
            k,
            vec![
                Kind::Deprecated,
                Kind::Deprecated,
                Kind::Invalid,
                Kind::Retired
            ],
            "{f:#?}"
        );
        assert!(
            f.iter()
                .any(|f| f.text.starts_with("tabs.tile.ratio is now panes.ratio"))
        );
        assert!(f.iter().any(|f| f.text.starts_with("tabs.layout is gone")));
        // auth.cookies.persist_session takes no URL pattern.
        assert!(
            f.iter()
                .any(|f| f.text.contains("does not support URL patterns")),
            "{f:#?}"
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
        assert!(texts.iter().any(|(k, t)| *k == Kind::Deprecated
            && t.contains("\",b\"")
            && t.contains("tile-focus is now pane-focus")));
        // Aliases resolve the way the command line resolves them.
        assert!(texts.iter().any(|(k, t)| *k == Kind::Deprecated
            && t.contains("\",c\"")
            && t.contains("tile-zoom is now pane-promote")));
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
        assert!(f[0].text.contains("tile-count does nothing"));
    }
}
