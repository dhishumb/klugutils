//! A one-time look at kludge's own store, so a teammate who has kludge
//! set up gets the same agent in issei without typing it again. kludge
//! keeps its config as TOML text in its `kv` table; only the `[[agents]]`
//! entries of kind `acp` are read. Nothing is written there.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

/// One ACP agent kludge knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KludgeAgent {
    pub name: String,
    pub command: Vec<String>,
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
    env: std::collections::BTreeMap<String, String>,
}

/// The ACP agents in kludge's config; `None` when there is no store.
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

/// The `[[agents]]` of kind `acp` with a command, in file order.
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
        .filter(|a| a.kind == "acp" && !a.command.is_empty())
        .map(|a| KludgeAgent {
            name: a.name,
            command: a.command,
            env: a.env.into_iter().map(|(k, v)| format!("{k}={v}")).collect(),
        })
        .collect()
}

/// The agent to copy: `claude` if present, else the first.
pub fn pick(agents: &[KludgeAgent]) -> Option<&KludgeAgent> {
    agents
        .iter()
        .find(|a| a.name == "claude")
        .or_else(|| agents.first())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG: &str = r#"
[[agents]]
name = "copilot"
kind = "acp"
command = ["gh-copilot-acp"]

[[agents]]
name = "claude"
kind = "acp"
command = ["claude-code-acp"]
[agents.env]
CLAUDE_CONFIG_DIR = "/x"

[[agents]]
name = "ollama"
kind = "ollama"
endpoint = "http://localhost:11434"
"#;

    #[test]
    fn parses_acp_agents_and_picks_claude() {
        let a = parse_agents(CFG);
        assert_eq!(a.len(), 2);
        assert_eq!(a[1].env, vec!["CLAUDE_CONFIG_DIR=/x"]);
        assert_eq!(pick(&a).unwrap().command, vec!["claude-code-acp"]);
        assert!(parse_agents("not = [toml").is_empty());
        assert!(pick(&[]).is_none());
    }

    #[test]
    fn reads_the_kv_row() {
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
        let a = agents(&db).unwrap().unwrap();
        assert_eq!(a.len(), 2);
    }
}
