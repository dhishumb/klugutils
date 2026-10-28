//! The names 1.0.0 removed, kept only for the message. A config, `:set`, RPC `config.*`,
//! a binding or `ermine --check-config` that still names one is told what to write
//! instead, not just "no such setting" or "no such command". Nothing here makes an old
//! name work: a removed setting is skipped (the rest of the file applies), a removed
//! command does not run.

/// What a removed name was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Setting,
    Command,
}

/// `(kind, name, replacement, note)`. `replacement` is the setting or command line to use
/// instead, `""` when nothing replaces it one to one; `note` says what to do or why, `""`
/// when the replacement says it all.
pub const REMOVED: &[(Kind, &str, &str, &str)] = &[
    (Kind::Setting, "auth.netrc", "auth.netrc.enabled", ""),
    (
        Kind::Setting,
        "content.cookies.persist_session",
        "auth.cookies.persist_session",
        "",
    ),
    (Kind::Setting, "tabs.tile.ratio", "panes.ratio", ""),
    (
        Kind::Setting,
        "tabs.layout",
        "panes.layout",
        "a tab has its own panes now, and pane-zoom shows one at a time",
    ),
    (
        Kind::Setting,
        "tabs.tile.panes",
        "",
        "tabs are no longer tiled; a tab has its own panes (pane-new)",
    ),
    (Kind::Command, "tile-focus", "pane-focus", ""),
    (Kind::Command, "tile-zoom", "pane-promote", ""),
    (Kind::Command, "tile-ratio", "pane-ratio", ""),
    (Kind::Command, "tile-toggle", "pane-layout toggle", ""),
    (
        Kind::Command,
        "tile-count",
        "",
        "remove the binding; panes are opened with pane-new",
    ),
];

/// The message for a removed setting, `None` for any other name.
pub fn setting(name: &str) -> Option<String> {
    lookup(Kind::Setting, name)
}

/// The message for a removed command, `None` for any other name.
pub fn command(name: &str) -> Option<String> {
    lookup(Kind::Command, name)
}

fn lookup(kind: Kind, name: &str) -> Option<String> {
    let (_, name, instead, note) = REMOVED.iter().find(|r| r.0 == kind && r.1 == name)?;
    Some(match (instead.is_empty(), note.is_empty()) {
        (false, true) => format!("{name} was removed in 1.0.0; use {instead}"),
        (false, false) => format!("{name} was removed in 1.0.0; use {instead} ({note})"),
        (true, _) => format!("{name} was removed in 1.0.0: {note}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_commands;
    use crate::config::spec;

    #[test]
    fn removed_names_are_gone_and_their_replacements_exist() {
        let reg = builtin_commands();
        for (kind, name, instead, note) in REMOVED {
            assert!(
                !instead.is_empty() || !note.is_empty(),
                "{name}: say what replaces it or why nothing does"
            );
            match kind {
                Kind::Setting => {
                    assert!(spec(name).is_none(), "{name} is still a setting");
                    assert!(reg.get(name).is_none(), "{name} is a command");
                    if !instead.is_empty() {
                        assert!(spec(instead).is_some(), "{instead} is no setting");
                    }
                }
                Kind::Command => {
                    assert!(reg.get(name).is_none(), "{name} is still a command");
                    if let Some(first) = instead.split_whitespace().next() {
                        assert!(reg.get(first).is_some(), "{instead} is no command");
                    }
                }
            }
        }
    }

    #[test]
    fn messages() {
        assert_eq!(
            setting("auth.netrc").as_deref(),
            Some("auth.netrc was removed in 1.0.0; use auth.netrc.enabled")
        );
        assert_eq!(
            setting("tabs.layout").as_deref(),
            Some(
                "tabs.layout was removed in 1.0.0; use panes.layout (a tab has its own panes \
                 now, and pane-zoom shows one at a time)"
            )
        );
        assert_eq!(
            setting("tabs.tile.panes").as_deref(),
            Some(
                "tabs.tile.panes was removed in 1.0.0: tabs are no longer tiled; a tab has \
                 its own panes (pane-new)"
            )
        );
        assert_eq!(
            command("tile-toggle").as_deref(),
            Some("tile-toggle was removed in 1.0.0; use pane-layout toggle")
        );
        assert!(
            command("tile-count")
                .unwrap()
                .contains("remove the binding")
        );
        // Kinds do not cross, and current or unknown names have no message.
        assert_eq!(command("auth.netrc"), None);
        assert_eq!(setting("tile-focus"), None);
        assert_eq!(setting("auth.netrc.enabled"), None);
        assert_eq!(command("pane-focus"), None);
        assert_eq!(setting("nope"), None);
    }
}
