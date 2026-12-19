//! `kludge --help`: the session commands, then every command area with
//! the synopsis of each of its verbs. An area with a `VERBS` table (the
//! completions' and the key search's source) is printed from it, so a
//! verb added there is in the help too (`help_tests::
//! every_verb_is_in_the_help`); the rest are their usage constants or a
//! line here.

/// The session commands: what `kludge` with no area does.
const SESSIONS: &str = "  kludge                        Attach a client, starting the server if needed.
  kludge --tab <tab>            The same, the new session on that tab (-t; {tabs}).
  kludge <file>[:line[:col]] ...   Edit the files in a new session; exits when the last one closes (use as $EDITOR).
                                `:cq` exits 1; `+LINE <file>` works too; a new file needs a `/` or `.` in its path.
  kl [tab]                      `kludge` under a second name: `kl` attaches, `kl e` / `kl http` land on that tab.
                                Under `kl` one argument that names a tab wins: `kl notes` is the Notes tab,
                                `kludge notes` the subcommand; anything else is `kludge`'s (`kl --list`).
                                A file of that name in the current directory wins over the tab: it is edited.
  kludge --tab http --request <path> [--profile <p>]
                                The HTTP tab with saved request <path> (collection/folder/name) open
                                (`kl http open <path>`); --profile pins its HTTP profile. Nothing is sent.
  kludge --list | -l            List running sessions.
  kludge --attach <id> | -a     Re-attach to a detached session.
  kludge --end <id>             End a session for good (closes it, not just detach).
  kludge --end-detached         End every session with no client attached.
  kludge --check-update         Ask the install checkout's remote for a newer vX.Y.Z tag now.
  kludge --standalone           Run single-process, no server (escape hatch).
  kludge --help | -h            Show this help.
  kludge --version | -V         Print the binary's release version.";

/// One command area: its name, what it is, the synopsis lines.
pub(crate) struct Area {
    pub name: &'static str,
    pub about: &'static str,
    /// Each verb's synopsis (`kludge <area> <verb> ...`); empty when this
    /// build lacks the area's feature.
    pub lines: Vec<String>,
    /// The feature this build lacks for it, if any.
    pub missing: Option<&'static str>,
}

/// The synopsis lines of a `VERBS` table: each usage's lines that start
/// `kludge ` (the rest say what the verb does).
fn synopses(verbs: &[(&str, &str)]) -> Vec<String> {
    let mut out = Vec::new();
    for (_, usage) in verbs {
        out.extend(usage_lines(usage));
    }
    out
}

/// The `kludge ...` lines of one usage text.
fn usage_lines(usage: &str) -> Vec<String> {
    usage
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("kludge "))
        .map(str::to_string)
        .collect()
}

fn area(name: &'static str, about: &'static str, lines: Vec<String>) -> Area {
    Area {
        name,
        about,
        lines,
        missing: None,
    }
}

#[cfg(not(all(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud")))]
fn not_built(name: &'static str, about: &'static str, feature: &'static str) -> Area {
    Area {
        name,
        about,
        lines: Vec::new(),
        missing: Some(feature),
    }
}

fn owned(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|l| l.to_string()).collect()
}

/// Every command area, in the help's order.
pub(crate) fn areas() -> Vec<Area> {
    let mut out = vec![
        area(
            "server",
            "the daemon every session runs in",
            owned(&["kludge server start | stop | status [--json] | restart"]),
        ),
        area(
            "config",
            "the config documents",
            synopses(crate::config_cmd::VERBS),
        ),
        area(
            "profile",
            "the profiles",
            synopses(crate::profile_cmd::VERBS),
        ),
        area("db", "the database", synopses(crate::db_cmd::VERBS)),
        area("debug", "the debugger", {
            let mut l = owned(&["kludge debug vscode [dir]"]);
            l.extend(usage_lines(crate::debug_cmd::SET_USAGE));
            l.extend(usage_lines(crate::debug_cmd::ENDED_USAGE));
            l.extend(usage_lines(crate::debug_cmd::RELAUNCH_USAGE));
            l.extend(usage_lines(crate::debug_cmd::CLOSE_USAGE));
            l.extend(usage_lines(crate::debug_cmd::JOIN_USAGE));
            l.extend(usage_lines(crate::debug_cmd::PROJECT_USAGE));
            l.extend(usage_lines(crate::debug_cmd::PROJECT_STOP_USAGE));
            l.extend(usage_lines(crate::debug_cmd::NATIVE_CHECK_USAGE));
            l
        }),
        area("kg", "the code index", synopses(crate::kg_cmd::VERBS)),
        area("keys", "the key search", synopses(crate::keys_cmd::VERBS)),
        area(
            "ask",
            "a one-shot answer from the store",
            usage_lines(crate::ask_cmd::USAGE),
        ),
    ];
    #[cfg(feature = "tab-http")]
    out.push(area("http", "the HTTP tab's requests", {
        let mut l = usage_lines(crate::http_cmd::IMPORT_USAGE);
        l.extend(owned(&[
            "kludge http run <collection[/folder]> [--data <rows.csv|rows.json>] [--env <profile>] [--report <out.xml|out.json>] [--iterations n] [--delay ms] [--bail]",
        ]));
        l.extend(usage_lines(crate::tab_open::OPEN_USAGE));
        l.extend(synopses(crate::http_cmd::VERBS));
        l
    }));
    #[cfg(not(feature = "tab-http"))]
    out.push(not_built("http", "the HTTP tab's requests", "tab-http"));
    #[cfg(feature = "tab-notes")]
    out.push(area("notes", "the notes", {
        let mut l = owned(&[
            "kludge notes import <dir> [--category-from-path] [--dry-run]",
            "kludge notes add --title <t> [--template decision] [--link <repo:path#sym>]... [--tag <t>]... [--category <c>] [--body-file <f>|-]",
        ]);
        l.extend(synopses(crate::notes_cmd::VERBS));
        l
    }));
    #[cfg(not(feature = "tab-notes"))]
    out.push(not_built("notes", "the notes", "tab-notes"));
    #[cfg(feature = "tab-cloud")]
    out.push(area("cloud", "the Cloud tab's services", {
        let mut l = owned(&[
            "kludge cloud check [profile] [--valkey <name> | --all-valkey]",
            "kludge cloud logout [profile | --all]",
            "kludge cloud valkey list | rm <name>",
        ]);
        l.extend(crate::cloud_cmd::VALKEY_ADD_USAGE.split(", or ").map(|u| {
            match u.strip_prefix("cloud valkey ") {
                Some(rest) => format!("kludge cloud valkey {rest}"),
                None => format!("kludge cloud valkey {u}"),
            }
        }));
        l.extend(synopses(crate::cloud_cmd::quick::VERBS));
        l
    }));
    #[cfg(not(feature = "tab-cloud"))]
    out.push(not_built("cloud", "the Cloud tab's services", "tab-cloud"));
    out.extend([
        area(
            "embeddings",
            "the embedder",
            synopses(crate::embeddings_cmd::VERBS),
        ),
        area(
            "slm",
            "the local model's data, evals and benches",
            synopses(crate::slm_cmd::VERBS),
        ),
        area(
            "fetch-models",
            "the model downloads",
            owned(&[
                "kludge fetch-models [--force] [--model <name>]",
                "kludge fetch-models --llm [--force] [--model <name>]",
                "kludge fetch-models --llm --from <file>... [--force] [--model <name>]",
            ]),
        ),
        area(
            "models",
            "each agent's model list",
            owned(&["kludge models list", "kludge models refresh <agent>"]),
        ),
        area(
            "init",
            "the first-run wizard",
            owned(&["kludge init [--force]"]),
        ),
        area(
            "completions",
            "shell completion",
            owned(&["kludge completions zsh | bash | fish"]),
        ),
    ]);
    out
}

/// `kludge --help`'s text: the sessions, then [`areas`] with every
/// verb's synopsis.
pub(crate) fn help_text(version: &str, tabs: &str) -> String {
    let mut out = format!(
        ":(){{:k|:l|:u|:d|:g|:e&}};: {version} - terminal workbench\n\n\
         USAGE:\n{}\n\n\
         COMMANDS (`kludge <area> --help` says what each verb does):\n",
        SESSIONS.replace("{tabs}", tabs)
    );
    for a in areas() {
        out.push_str(&format!("\n  {} - {}", a.name, a.about));
        if let Some(feature) = a.missing {
            out.push_str(&format!(" (not in this build: feature {feature})"));
        }
        out.push('\n');
        for l in &a.lines {
            out.push_str("    ");
            out.push_str(l);
            out.push('\n');
        }
    }
    out.push_str("\nOverride the database file with KLUDGE_DB_PATH=/path/kludge.db.");
    out
}
