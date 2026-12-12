//! `DEFAULT_TOML` lists every key the config structs accept, and parses
//! to `Config::default()`.
//!
//! The accepted keys come from the structs themselves: a sample config is
//! serialized and walked. `Config::default()` covers every field that
//! serializes; the fields it leaves out (an `Option` that is `None`, a
//! table keyed by name, an empty array of tables) are filled by the
//! samples below, each a struct literal with no `..Default::default()`,
//! so a new field there fails to compile until it is added here - and
//! then fails the test until `DEFAULT_TOML` lists it.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

fn sample_agent() -> AgentConfig {
    AgentConfig {
        name: "example".into(),
        kind: "echo".into(),
        command: vec!["x".into()],
        roles: vec!["chat".into()],
        weight: 1.0,
        shim: Some("x".into()),
        env: BTreeMap::new(),
        description: String::new(),
        timeout_ms: 0,
        system_prompt: Some("x".into()),
        endpoint: Some("http://localhost:11434".into()),
        model: Some("x".into()),
        models: vec![ModelEntry {
            id: "x".into(),
            multiplier: 1.0,
            tier: "standard".into(),
            aliases: vec!["y".into()],
            confirm: false,
        }],
        default_model: Some("x".into()),
        fallback_model: Some("x".into()),
        policy: AgentPolicy {
            max_multiplier: 0.0,
            prefer_free: false,
            warn_above: 0.0,
            daily_budget_units: 0.0,
        },
        help: Some("full".into()),
        second_look: SECOND_LOOK_SECTIONS,
        second_look_guard: SECOND_LOOK_GUARD,
        second_look_mode: SecondLookMode::Force,
    }
}

/// `Config::default()` with every optional field set and one entry in
/// every name-keyed table and array of tables.
fn sample_config() -> Config {
    let mut cfg = Config {
        agents: vec![sample_agent()],
        ..Default::default()
    };
    cfg.policy.roles.insert(
        // The name the template's commented example uses.
        "review".into(),
        RoleBinding {
            agent: "x".into(),
            model: "x".into(),
            confirm: Some(true),
        },
    );
    cfg.chat.help_docs = vec![HelpDocs {
        name: "x".into(),
        about: "x".into(),
        docs: vec!["~/x".into()],
    }];
    cfg.git.commands = vec![GitCommand {
        key: "x".into(),
        name: "x".into(),
        command: "x".into(),
        confirm: false,
    }];
    cfg.coder.roles = CoderRoles {
        planner: Some("x".into()),
        coder: Some("x".into()),
        reviewer: Some("x".into()),
    };
    cfg.coder.ship = CoderShipConfig {
        test: Some(vec![]),
        format: Some(vec![]),
        pre_commit: Some(vec![]),
        mode: Some("fast".into()),
        llm_derive_profile: false,
        llm_derive_timeout_ms: 8000,
        prompt_template: Some(String::new()),
        draft_agent: Some("x".into()),
    };
    cfg
}

/// The leaf keys of `v` as dotted paths (`chat.rag_top_k`), an element of
/// an array of tables as `[]` (`agents[].models[].id`). An empty table (a
/// map whose keys the user picks: `routes`, `extra_headers`, `env`) is a
/// leaf.
fn walk(prefix: &str, v: &toml::Value, out: &mut BTreeSet<String>) {
    let join = |k: &str| {
        if prefix.is_empty() {
            k.to_string()
        } else {
            format!("{prefix}.{k}")
        }
    };
    match v {
        toml::Value::Table(t) if !t.is_empty() => {
            for (k, v) in t {
                walk(&join(k), v, out);
            }
        }
        toml::Value::Array(a) if a.first().is_some_and(toml::Value::is_table) => {
            for x in a {
                walk(&format!("{prefix}[]"), x, out);
            }
        }
        _ => {
            out.insert(prefix.to_string());
        }
    }
}

/// Every key the structs accept (see the module comment).
fn accepted_keys() -> BTreeSet<String> {
    let value = toml::Value::try_from(sample_config()).expect("the sample serializes");
    let mut out = BTreeSet::new();
    walk("", &value, &mut out);
    out
}

/// `[x.y]` / `[[x.y]]` (after an optional `#`): the path and whether it
/// is an array of tables. Prose like `[ ] providers` is not a header.
fn header(line: &str) -> Option<(String, bool)> {
    let (inner, array) = if let Some(r) = line.strip_prefix("[[") {
        (r.split_once("]]")?, true)
    } else {
        (line.strip_prefix('[')?.split_once(']')?, false)
    };
    let (path, rest) = inner;
    let rest = rest.trim();
    let ok = !path.is_empty()
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-');
    (ok && (rest.is_empty() || rest.starts_with('#'))).then(|| (path.to_string(), array))
}

/// The bare key a `key = value` line sets (after an optional `#`).
fn key_of(line: &str) -> Option<&str> {
    let end = line
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(line.len());
    let (key, rest) = line.split_at(end);
    let starts = key
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    let rest = rest.trim_start();
    (starts && rest.starts_with('=') && !rest.starts_with("==")).then_some(key)
}

/// What `text` mentions, live or commented: every table header, and every
/// `key = value` line as `<table>.<key>`, in the walk's spelling (an
/// array of tables as `[]`).
fn template_keys(text: &str) -> BTreeSet<String> {
    let mut arrays: BTreeSet<String> = BTreeSet::new();
    let mut table = String::new();
    let mut out = BTreeSet::new();
    for raw in text.lines() {
        let mut line = raw.trim();
        if let Some(rest) = line.strip_prefix('#') {
            line = rest.trim();
        }
        if let Some((path, array)) = header(line) {
            if array {
                arrays.insert(path.clone());
            }
            let mut raw_prefix = String::new();
            table.clear();
            for seg in path.split('.') {
                if !raw_prefix.is_empty() {
                    raw_prefix.push('.');
                    table.push('.');
                }
                raw_prefix.push_str(seg);
                table.push_str(seg);
                if arrays.contains(&raw_prefix) {
                    table.push_str("[]");
                }
            }
            out.insert(table.clone());
            continue;
        }
        if let Some(key) = key_of(line) {
            out.insert(if table.is_empty() {
                key.to_string()
            } else {
                format!("{table}.{key}")
            });
        }
    }
    out
}

/// Every accepted key and each table above it (`agents[]`,
/// `agents[].models[]`, `policy.roles.review`).
fn with_ancestors(keys: &BTreeSet<String>) -> BTreeSet<String> {
    let mut out = keys.clone();
    for k in keys {
        for (i, c) in k.char_indices() {
            if c == '.' {
                out.insert(k[..i].to_string());
            }
        }
    }
    out
}

/// The standard: every key the structs accept is in `DEFAULT_TOML`, as a
/// live or commented line under its table. A new field (or a new optional
/// one in a sample above) fails here until the template lists it.
#[test]
fn every_accepted_key_is_in_default_toml() {
    let accepted = accepted_keys();
    // The walk itself sees the keys it must (the samples did their job).
    for k in [
        "agents[].models[].confirm",
        "agents[].policy.daily_budget_units",
        "agents[].shim",
        "agents[].help",
        "policy.roles.review.confirm",
        "coder.ship.prompt_template",
        "coder.roles.reviewer",
        "chat.help_docs[].docs",
        "git.commands[].confirm",
        "router.embeddings.network.extra_headers",
        "routes",
    ] {
        assert!(accepted.contains(k), "the walk misses {k}: {accepted:#?}");
    }
    let listed = template_keys(DEFAULT_TOML);
    let missing: Vec<&String> = accepted.iter().filter(|k| !listed.contains(*k)).collect();
    assert!(
        missing.is_empty(),
        "accepted by the config structs but not listed in DEFAULT_TOML (add a commented line \
         with the default and a few words): {missing:#?}"
    );
}

/// The other way round: every key line in `DEFAULT_TOML` (live or
/// commented) names a key the structs accept, so a typo or a removed
/// key in the template fails too.
#[test]
fn default_toml_lists_no_unknown_key() {
    let known = with_ancestors(&accepted_keys());
    let unknown: Vec<String> = template_keys(DEFAULT_TOML)
        .into_iter()
        .filter(|k| !known.contains(k))
        .collect();
    assert!(
        unknown.is_empty(),
        "DEFAULT_TOML names keys no config struct accepts: {unknown:#?}"
    );
}

/// `DEFAULT_TOML` parses, warning-free, to `Config::default()` for every
/// key but the two the template ships on purpose: its `[[agents]]`
/// (ollama, claude, copilot, echo; the struct default is echo alone) and
/// its `[routes]` (the struct default is none).
#[test]
fn default_toml_parses_to_the_default_config() {
    let (parsed, warnings) = Config::from_toml_str(DEFAULT_TOML).expect("DEFAULT_TOML parses");
    assert!(warnings.is_empty(), "{warnings:?}");
    let as_table = |c: &Config| match toml::Value::try_from(c).unwrap() {
        toml::Value::Table(mut t) => {
            t.remove("agents");
            t.remove("routes");
            t
        }
        other => panic!("not a table: {other}"),
    };
    let (shipped, default) = (as_table(&parsed), as_table(&Config::default()));
    for (k, v) in &default {
        assert_eq!(
            shipped.get(k),
            Some(v),
            "[{k}] differs from Config::default()"
        );
    }
    assert_eq!(shipped, default);
    assert!(parsed.routes.len() > 1, "the template ships its routes");
    assert_eq!(
        parsed
            .agents
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        ["ollama", "claude", "copilot", "echo"]
    );
}

/// The commented block of `DEFAULT_TOML` starting at the line `start`, up
/// to the first line that is not a comment, with one `#` taken off.
fn uncommented_block(start: &str) -> String {
    let at = DEFAULT_TOML
        .find(start)
        .unwrap_or_else(|| panic!("{start} not in DEFAULT_TOML"));
    DEFAULT_TOML[at..]
        .lines()
        .take_while(|l| l.starts_with('#'))
        .map(|l| l.strip_prefix("# ").unwrap_or(&l[1..]))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The reference blocks added for the keys with no live default parse
/// when a user uncomments them, and set what they say.
#[test]
fn the_commented_reference_blocks_parse_when_uncommented() {
    let text = [
        "# [policy.roles.review]\n",
        "# [router.embeddings.network]\n",
        "# [[agents]]\n# name          = \"example\"",
        "# [coder.ship]\n",
    ]
    .map(uncommented_block)
    .join("\n\n");
    let (cfg, warnings) = Config::from_toml_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(cfg.policy.roles["review"].agent, "claude");
    assert_eq!(cfg.agents.len(), 1, "{text}");
    let a = &cfg.agents[0];
    assert_eq!(a.name, "example");
    assert_eq!(a.models.len(), 1);
    assert_eq!(a.models[0].id, "opus");
    assert_eq!(a.env.get("RUST_LOG").map(String::as_str), Some("info"));
    assert_eq!(a.help.as_deref(), Some("full"));
    assert_eq!(cfg.coder.ship.draft_agent.as_deref(), Some("claude"));
    assert_eq!(cfg.coder.ship.llm_derive_timeout_ms, 8000);
    assert_eq!(cfg.router.embeddings.network.timeout_ms, 0);
}

/// The scanner reads headers and keys the way the tests above need.
#[test]
fn the_template_scanner_reads_headers_and_keys() {
    let text = "\
[chat]\n\
x = 1\n\
# y = 2      # a comment\n\
# A prose line, and = not a key\n\
# [[agents]]\n\
# name = \"a\"\n\
# [[agents.models]]\n\
# id = \"m\"\n\
# [agents.policy]\n\
# max_multiplier = 0.0\n\
# The sidebar's [ ] providers\n\
[routes]\n\
\"contains:fix\" = [\"a\"]\n";
    let got: Vec<String> = template_keys(text).into_iter().collect();
    assert_eq!(
        got,
        [
            "agents[]",
            "agents[].models[]",
            "agents[].models[].id",
            "agents[].name",
            "agents[].policy",
            "agents[].policy.max_multiplier",
            "chat",
            "chat.x",
            "chat.y",
            "routes",
        ]
    );
}
