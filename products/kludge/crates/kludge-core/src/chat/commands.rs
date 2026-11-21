//! The chat's `!` commands: one table (docs/plans/help-one-source.md).
//! Each row is `(usage, short, what it does)`; the usage's first word is
//! the command `ChatPane::run_command` matches. The command palette's
//! `!` entries ([`palette_commands`]), `!help` ([`help_lines`]), the `?`
//! modal's "Chat commands" section and `docs/guides/keys.md` all come
//! from it, so a command can't be described three ways again.

use kludge_tab_api::HelpTable;

/// Every chat command, as the user types it. A row whose usage starts
/// `!<` is a form, not a command name (the per-message agent override):
/// the palette leaves it out.
pub(crate) const CHAT_COMMANDS: HelpTable = HelpTable {
    title: "Chat commands (!)",
    here: "Here: chat commands",
    keys: &[
        (
            "!help",
            "list commands",
            "List the chat commands and the transcript's keys",
        ),
        (
            "!agents",
            "agents",
            "List the configured agents and this session's state",
        ),
        (
            "!route <name|auto>",
            "pin an agent",
            "Send every turn to agent <name>; !route auto unpins it (the router decides again)",
        ),
        (
            "!<agent> [model|@model-id] <prompt>",
            "one turn to an agent",
            "Send this one prompt to the configured agent <agent>, optionally with one of its models (an alias from its models, or @ and a literal model id)",
        ),
        (
            "!broadcast",
            "fan out the next prompt",
            "Toggle: the next prompt goes to every matching agent, merged by the broadcast strategy",
        ),
        (
            "!strategy [first-good|vote|none|auto]",
            "broadcast merge",
            "Show or set how a broadcast's answers are merged; auto goes back to [chat] broadcast_strategy",
        ),
        (
            "!attach <path>",
            "attach a file",
            "Queue a file as context for your next turn",
        ),
        (
            "!file <path[:start[-end]]>",
            "attach lines",
            "Read a file, or a line range of it, into your next turn's context",
        ),
        (
            "!grep <pattern>",
            "attach a grep",
            "Run rg (else grep) in this session's directory; the output is queued as context",
        ),
        (
            "!sh <cmd>",
            "attach a command's output",
            "Run sh -c <cmd> in this session's directory; the output is queued as context",
        ),
        (
            "!detach",
            "clear attachments",
            "Clear the queued attachments (also @x)",
        ),
        (
            "!ctx",
            "show the context",
            "Show what your next turn would carry from the active tab",
        ),
        (
            "!apply [--yolo]",
            "run the plan",
            "Execute the last plan an agent gave, a step at a time (y / Enter runs a step, n skips it, a runs the rest, q aborts); --yolo runs every step without asking",
        ),
        (
            "!agent [--dry] <task>",
            "coder run",
            "The coder loop: plan, generate each step, then an !apply-style confirm and run; --dry shows the run's setup with no agent call",
        ),
        (
            "!skip [n...]",
            "skip steps",
            "While a plan waits for its confirm: skip steps n... (no number: list the skipped ones)",
        ),
        (
            "!unskip [n...|all]",
            "unskip steps",
            "While a plan waits for its confirm: run steps n... (or all) again",
        ),
        (
            "!runs",
            "coder runs",
            "List the saved coder runs, newest first",
        ),
        ("!run <id>", "one run", "Show one saved coder run in full"),
        (
            "!resume [id]",
            "resume a run",
            "Resume a coder run that did not finish (default: the newest)",
        ),
        (
            "!plan-deps",
            "step groups",
            "Show the current plan's step-dependency groups (also !plandeps)",
        ),
        (
            "!ship <path...>|--modified|--staged|--since <ref>|--last <n> [--commit|--pr]",
            "test + format",
            "Run the test and format pass over the files (paths, or a git range, at most 20); --commit / --pr hand them to the Git tab's pipeline",
        ),
        (
            "!index [path|--all] [--reset]",
            "index code",
            "Index a root (default: this session's directory) or every root (--all: the indexed ones and [coder.index] roots); --reset empties the index first",
        ),
        (
            "!search <query>",
            "search the index",
            "Hybrid search of the code index (vectors, full text, the symbol names in the query); text matches only when the embedder fails",
        ),
        (
            "!design <question>",
            "design question",
            "The code graph around the question, cut cheapest first to [chat] design_budget_tokens: the counts first, y sends it to the agent, then y saves the answer as a decision note",
        ),
        (
            "!why <symbol|path|repo:path#qualname> [--explain]",
            "why is it so",
            "The decisions, notes, uses and commits behind a symbol or file; --explain asks the agent to explain them",
        ),
        (
            "!tree",
            "project tree",
            "Show the directory map the last !index captured",
        ),
        (
            "!rules [reload]",
            "rules",
            "List the merged rules and lints (reload re-reads them first)",
        ),
        (
            "!lint <path>",
            "lint a file",
            "Run the [[lints]] rules over one file",
        ),
        (
            "!usage",
            "token usage",
            "Token totals per agent this session (also !cost)",
        ),
        (
            "!cancel",
            "cancel turns",
            "Cancel the turn every live agent session is running",
        ),
        (
            "!reset [all]",
            "drop a session",
            "Drop the current agent's session (all: every agent's); the next turn starts fresh",
        ),
        ("!reload", "reload config", "Re-read the config documents"),
        (
            "!clear",
            "clear the transcript",
            "Clear the transcript on screen (the agents' sessions stay live)",
        ),
        (
            "!save <name>",
            "save transcript",
            "Save the transcript by name in the store",
        ),
        (
            "!load <name>",
            "load transcript",
            "Append a saved transcript to the chat",
        ),
        (
            "!transcripts",
            "saved transcripts",
            "List the saved transcripts",
        ),
    ],
};

/// The command a usage row names: `!route <name|auto>` -> `route`;
/// `None` for a form (`!<agent> ...`).
pub(crate) fn command_name(usage: &'static str) -> Option<&'static str> {
    let word = usage.split_whitespace().next()?.strip_prefix('!')?;
    (!word.is_empty() && !word.starts_with('<')).then_some(word)
}

/// The palette's `!` entries: `(command, what it does)` per command row.
pub(crate) fn palette_commands() -> Vec<(&'static str, &'static str)> {
    CHAT_COMMANDS
        .keys
        .iter()
        .filter_map(|(usage, _, what)| command_name(usage).map(|c| (c, *what)))
        .collect()
}

/// `!help`'s lines: each usage, then what it does indented under it,
/// then the transcript's keys. ASCII only.
pub(crate) fn help_lines() -> Vec<String> {
    let mut out = Vec::new();
    for (usage, _, what) in CHAT_COMMANDS.keys {
        out.push((*usage).to_string());
        out.push(format!("    {what}"));
    }
    let picker: Vec<String> = crate::global_help::CHAT_PICKER
        .keys
        .iter()
        .map(|(k, short, _)| format!("{k} {short}"))
        .collect();
    out.push(format!(
        "@ (empty input): the @ picker - {}",
        picker.join(" | ")
    ));
    out.push("scroll: Up/Down line | PgUp/PgDn page | Home top | End follow".to_string());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `"cmd" =>` / `"cmd" | "alias" =>` arms of `run_command`'s match.
    fn parser_commands() -> Vec<String> {
        let src = include_str!("../chat.rs");
        let start = src.find("fn run_command<").expect("run_command");
        let body = &src[start..];
        let end = body.find("other => {").expect("the fallback arm");
        let mut out = Vec::new();
        for line in body[..end].lines() {
            let t = line.trim();
            let Some((pats, _)) = t.split_once("=>") else {
                continue;
            };
            for p in pats.split('|') {
                let p = p.trim();
                if let Some(name) = p.strip_prefix('"').and_then(|p| p.strip_suffix('"')) {
                    out.push(name.to_string());
                }
            }
        }
        out
    }

    /// The table and the parser agree: every command row is an arm of
    /// `run_command`, and every arm is a row (an alias named in its
    /// row's text: `!usage` "also !cost").
    #[test]
    fn the_table_is_the_parser() {
        let arms = parser_commands();
        assert!(arms.len() > 30, "{arms:?}");
        let names: Vec<&str> = CHAT_COMMANDS
            .keys
            .iter()
            .filter_map(|(u, _, _)| command_name(u))
            .collect();
        for n in &names {
            assert!(
                arms.iter().any(|a| a == n),
                "!{n} is not an arm of run_command"
            );
        }
        for a in &arms {
            let named = names.contains(&a.as_str())
                || CHAT_COMMANDS
                    .keys
                    .iter()
                    .any(|(_, _, what)| what.contains(&format!("!{a}")));
            assert!(named, "run_command's !{a} is not in CHAT_COMMANDS");
        }
    }

    /// Rows are ASCII, unique, with a usage, a short form and a full
    /// one; `!help` is ASCII (it was `┗━` once) and names every row.
    #[test]
    fn rows_and_help_are_ascii_and_complete() {
        let mut seen = std::collections::HashSet::new();
        for (u, short, what) in CHAT_COMMANDS.keys {
            assert!(u.starts_with('!'), "{u}");
            assert!(!short.is_empty() && !what.is_empty(), "{u}");
            assert!(u.is_ascii() && short.is_ascii() && what.is_ascii(), "{u}");
            assert!(seen.insert(*u), "{u} twice");
        }
        let help = help_lines();
        for l in &help {
            assert!(l.is_ascii(), "{l}");
        }
        for (u, _, _) in CHAT_COMMANDS.keys {
            assert!(help.iter().any(|l| l == u), "{u} not in !help");
        }
    }

    /// The forms the parser reads are named: `!route auto` (never
    /// `default`), the per-message agent override, `!index --all`,
    /// `!design`, `!why`; `!search` is hybrid; `!apply` runs the plan;
    /// `!strategy` is the broadcast merge.
    #[test]
    fn the_rows_say_what_the_parser_does() {
        let row = |cmd: &str| {
            CHAT_COMMANDS
                .keys
                .iter()
                .find(|(u, _, _)| u.split_whitespace().next() == Some(cmd))
                .unwrap_or_else(|| panic!("{cmd}"))
        };
        assert!(row("!route").0.contains("auto") && !row("!route").2.contains("default"));
        assert!(row("!<agent>").0.contains("@model-id"));
        assert!(row("!index").0.contains("--all"));
        assert!(row("!search").2.contains("Hybrid"));
        assert!(row("!apply").2.contains("plan"));
        assert!(row("!strategy").0.contains("first-good|vote|none|auto"));
        for c in ["!design", "!why", "!ship", "!agent"] {
            row(c);
        }
        // The palette leaves the override form out.
        let palette = palette_commands();
        assert!(palette.iter().all(|(c, _)| !c.starts_with('<')));
        assert!(palette.iter().any(|(c, _)| *c == "design"));
    }
}
