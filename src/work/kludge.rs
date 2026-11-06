//! A one-time look at kludge's own store, so a machine that has kludge
//! set up gets the same agents in issei without typing them again.
//! kludge keeps its config as TOML text in its `kv` table; only the
//! `[[agents]]` entries are read. Nothing is written there.
//!
//! What is copied: every `ollama`-kind agent becomes a local server
//! (`name=endpoint`, aalpaca first), and the `acp` agent named copilot
//! (else the first ACP one that is not claude) becomes the ACP command.
//! Claude is never copied (the user's rule). The copy runs once, on the
//! first start after it was added (`WorkConfig::kludge_agents_imported`),
//! and `issei kludge` shows or re-applies it.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::config::WorkConfig;

/// One agent kludge knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KludgeAgent {
    pub name: String,
    /// `acp`, `ollama`, `echo`, …
    pub kind: String,
    pub command: Vec<String>,
    pub endpoint: String,
    pub model: String,
    /// `KEY=value` pairs.
    pub env: Vec<String>,
}

#[derive(serde::Deserialize, Default)]
struct Doc {
    #[serde(default)]
    agents: Vec<AgentEntry>,
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct AgentEntry {
    name: String,
    kind: String,
    command: Vec<String>,
    endpoint: String,
    model: String,
    env: std::collections::BTreeMap<String, String>,
}

/// The agents in kludge's config; `None` when there is no store.
pub fn agents(db: &Path) -> anyhow::Result<Option<Vec<KludgeAgent>>> {
    if !db.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    let raw: Option<Vec<u8>> = conn
        .query_row(
            "SELECT value FROM kv WHERE tbl = 'config/docs' AND CAST(key AS TEXT) = 'config'",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(raw) = raw else {
        return Ok(Some(Vec::new()));
    };
    let text = String::from_utf8_lossy(&raw);
    Ok(Some(parse_agents(&text)))
}

/// The agents however kludge's config is reached (see
/// `kludge_cli::Source`): `None` when there is no kludge at all, an
/// error for an encrypted store with no `kludge` to ask or a kludge
/// that did not answer. The config text may hold secrets: only the
/// agent fields are taken from it and it is never logged.
pub fn agents_via(cfg: &WorkConfig) -> anyhow::Result<Option<Vec<KludgeAgent>>> {
    use super::kludge_cli::Source;
    match Source::from(cfg) {
        Source::Cli { command, .. } => {
            let text = super::kludge_cli::config_text(&command)?;
            Ok(Some(parse_agents(&text)))
        }
        Source::File(db) => agents(&db),
        s @ Source::Encrypted(_) => anyhow::bail!("{}", s.describe()),
        Source::None => Ok(None),
    }
}

/// The `[[agents]]`, in file order, `echo` left out.
pub fn parse_agents(config_toml: &str) -> Vec<KludgeAgent> {
    let doc: Doc = match toml::from_str(config_toml) {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!("kludge config did not parse: {e}");
            return Vec::new();
        }
    };
    doc.agents
        .into_iter()
        .filter(|a| a.kind != "echo" && !a.name.is_empty())
        .map(|a| KludgeAgent {
            name: a.name,
            kind: a.kind,
            command: a.command,
            endpoint: a.endpoint.trim_end_matches('/').to_string(),
            model: a.model,
            env: a.env.into_iter().map(|(k, v)| format!("{k}={v}")).collect(),
        })
        .collect()
}

fn is_claude(a: &KludgeAgent) -> bool {
    a.name.to_ascii_lowercase().contains("claude")
        || a.command
            .first()
            .map(|c| c.rsplit('/').next().unwrap_or(c))
            .is_some_and(|c| c.starts_with("claude"))
}

/// Copy what applies into `cfg`; the lines say what changed (empty =
/// nothing to copy).
pub fn apply(cfg: &mut WorkConfig, agents: &[KludgeAgent]) -> Vec<String> {
    let mut changed = Vec::new();
    // Local servers: the ollama-kind agents, aalpaca first, then the
    // defaults issei knows that kludge does not list (by URL).
    let mut servers: Vec<(String, String)> = agents
        .iter()
        .filter(|a| a.kind == "ollama" && !a.endpoint.is_empty())
        .map(|a| (a.name.clone(), a.endpoint.clone()))
        .collect();
    servers.sort_by_key(|(n, _)| !n.to_ascii_lowercase().contains("alpaca"));
    if !servers.is_empty() {
        for d in WorkConfig::default().local_servers {
            if let Some((n, u)) = super::local::parse_server(&d)
                && !servers.iter().any(|(_, su)| *su == u)
            {
                servers.push((n, u));
            }
        }
        let list: Vec<String> = servers.iter().map(|(n, u)| format!("{n}={u}")).collect();
        if list != cfg.local_servers {
            changed.push(format!("work: local servers = {}", list.join(", ")));
            cfg.local_servers = list;
        }
    }
    // The ACP command: copilot, else the first ACP agent that is not
    // claude.
    let acp: Vec<&KludgeAgent> = agents
        .iter()
        .filter(|a| a.kind == "acp" && !a.command.is_empty() && !is_claude(a))
        .collect();
    if let Some(a) = acp
        .iter()
        .find(|a| a.name.to_ascii_lowercase().contains("copilot"))
        .or_else(|| acp.first())
    {
        // Copied only when the program is here: a stale entry must not
        // break the fallback.
        let program = a.command[0].as_str();
        let here = which::which(program).is_ok() || std::path::Path::new(program).is_file();
        if a.command != cfg.agent_command && !here {
            changed.push(format!(
                "work: agent command kept ({}): kludge's `{}` runs `{program}`, not on PATH here",
                cfg.agent_command.join(" "),
                a.name
            ));
        } else if a.command != cfg.agent_command {
            changed.push(format!(
                "work: agent command = {} (kludge's `{}`)",
                a.command.join(" "),
                a.name
            ));
            cfg.agent_command = a.command.clone();
        }
        if !a.env.is_empty() && a.env != cfg.agent_env {
            changed.push(format!("work: agent env = {} pair(s)", a.env.len()));
            cfg.agent_env = a.env.clone();
        }
    }
    changed
}

/// The one-time copy: when it has not run yet and kludge's store is
/// there, apply it, mark it done and return the lines for the notice.
/// `None` = nothing happened (already done, or no store).
pub fn import_once(cfg: &mut WorkConfig) -> Option<Vec<String>> {
    if cfg.kludge_agents_imported {
        return None;
    }
    let found = match agents_via(cfg) {
        Ok(Some(a)) => a,
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!("kludge: {e}");
            return None;
        }
    };
    let mut lines = apply(cfg, &found);
    cfg.kludge_agents_imported = true;
    if lines.is_empty() {
        lines.push(format!(
            "kludge's agents ({}) match the settings already",
            found
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG: &str = r#"
[[agents]]
name = "aalpaca"
kind = "ollama"
endpoint = "http://127.0.0.1:11435/"
model = "llama3.1-8b"

[[agents]]
name = "claude"
kind = "acp"
command = ["claude"]

[[agents]]
name = "copilot"
kind = "acp"
command = ["true", "--acp"]
[agents.env]
GH_TOKEN = "x"

[[agents]]
name = "aider"
kind = "acp"
command = ["aider"]

[[agents]]
name = "echo"
kind = "echo"
"#;

    #[test]
    fn parses_and_applies_without_claude() {
        let a = parse_agents(CFG);
        assert_eq!(a.len(), 4, "echo is dropped");
        assert_eq!(a[0].endpoint, "http://127.0.0.1:11435");
        let mut cfg = WorkConfig::default();
        let lines = apply(&mut cfg, &a);
        assert_eq!(
            cfg.local_servers,
            vec![
                "aalpaca=http://127.0.0.1:11435",
                "ollama=http://127.0.0.1:11434"
            ],
            "kludge's server, then issei's other default"
        );
        assert_eq!(cfg.agent_command, vec!["true", "--acp"]);
        assert_eq!(cfg.agent_env, vec!["GH_TOKEN=x"]);
        assert!(
            lines
                .iter()
                .any(|l| l.contains("agent command = true --acp"))
        );
        // A command whose program is not here is reported, not copied.
        let mut stale = a.clone();
        stale[2].command = vec!["no-such-acp-binary-xyz".into()];
        let mut cfg2 = WorkConfig::default();
        let lines = apply(&mut cfg2, &stale);
        assert_eq!(cfg2.agent_command, vec!["copilot", "--acp"]);
        assert!(lines.iter().any(|l| l.contains("not on PATH")), "{lines:?}");
        // Applying again changes nothing.
        assert!(apply(&mut cfg, &a).is_empty());
        assert!(parse_agents("not = [toml").is_empty());
    }

    #[test]
    fn claude_alone_is_never_copied() {
        let a = parse_agents(
            "[[agents]]\nname = \"claude\"\nkind = \"acp\"\ncommand = [\"claude-code-acp\"]\n",
        );
        let mut cfg = WorkConfig::default();
        assert!(apply(&mut cfg, &a).is_empty());
        assert_eq!(cfg.agent_command, vec!["copilot", "--acp"]);
    }

    #[test]
    fn reads_the_kv_row_and_runs_once() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(agents(&dir.path().join("none.db")).unwrap(), None);
        let db = dir.path().join("kludge.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE kv(tbl TEXT, key BLOB, value BLOB, PRIMARY KEY(tbl,key)) WITHOUT ROWID;",
        )
        .unwrap();
        assert_eq!(agents(&db).unwrap(), Some(Vec::new()));
        conn.execute(
            "INSERT INTO kv VALUES ('config/docs', CAST('config' AS BLOB), ?1)",
            [CFG.as_bytes()],
        )
        .unwrap();
        assert_eq!(agents(&db).unwrap().unwrap().len(), 4);

        let mut cfg = WorkConfig {
            kludge_db: db.display().to_string(),
            ..WorkConfig::default()
        };
        let lines = import_once(&mut cfg).unwrap();
        assert!(!lines.is_empty());
        assert!(cfg.kludge_agents_imported);
        assert_eq!(import_once(&mut cfg), None, "once");
        // No store: nothing happens and the marker stays off.
        let mut cfg = WorkConfig {
            kludge_db: dir.path().join("none.db").display().to_string(),
            ..WorkConfig::default()
        };
        assert_eq!(import_once(&mut cfg), None);
        assert!(!cfg.kludge_agents_imported);
    }
}
