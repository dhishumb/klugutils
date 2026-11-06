//! What this machine has for the work half, and what the agent
//! setting should be: the local model servers (aalpaca, Ollama) asked
//! for their models, the ACP command looked up on `PATH`, kludge's
//! store looked for. `issei doctor` prints it; `--apply` (which the
//! install script runs) pins *work: agent* when it is `auto` and only
//! one kind exists: `acp` on a machine with no local server (work, on
//! Copilot), `local` on one with no ACP command. An explicit setting
//! is never changed, only checked against what is there.

use std::{path::PathBuf, time::Duration};

use crate::config::WorkConfig;

use super::{knowledge, local};

/// One local server, asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    pub url: String,
    /// The models it lists, or why it did not answer.
    pub models: Result<Vec<String>, String>,
}

/// kludge as the doctor found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kludge {
    pub source: crate::work::kludge_cli::Source,
    pub repos: Result<usize, String>,
}

impl Kludge {
    /// The doctor's line.
    pub fn line(&self) -> String {
        use crate::work::kludge_cli::Source;
        match (&self.source, &self.repos) {
            (Source::Cli { binary, store, .. }, Ok(n)) => format!(
                "kludge        {} ({n} repo(s) indexed; store {})",
                binary.display(),
                store.display()
            ),
            (Source::Cli { binary, .. }, Err(e)) => {
                format!("kludge        {} (did not answer: {e})", binary.display())
            }
            (Source::File(p), Ok(n)) => format!(
                "kludge store  {} ({n} repo(s) indexed; plaintext, kludge < 7)",
                p.display()
            ),
            (Source::File(p), Err(e)) => format!("kludge store  {} ({e})", p.display()),
            (Source::Encrypted(p), _) => format!(
                "kludge store  {} is encrypted (kludge 7.x); read through kludge, which is not on PATH",
                p.display()
            ),
            (Source::None, _) => "kludge store  none (fine: nothing needs it)".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub servers: Vec<Server>,
    /// The ACP command and where its binary was found (`None` = not on PATH).
    pub acp: Vec<String>,
    pub acp_path: Option<PathBuf>,
    /// kludge, when there is a store or a `kludge` to ask: how it is
    /// reached and how many repos it has indexed (or why it did not say).
    pub kludge: Option<Kludge>,
    /// *work: agent* as set.
    pub agent: String,
}

impl Report {
    pub fn any_server(&self) -> bool {
        self.servers.iter().any(|s| s.models.is_ok())
    }

    pub fn has_acp(&self) -> bool {
        self.acp_path.is_some()
    }
}

/// What to do with *work: agent*.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Leave it; the reason.
    Keep(String),
    /// Set it to this; the reason.
    Set(String, String),
}

/// Ask the servers (3 s each), look the ACP command up, look for kludge.
pub async fn report(cfg: &WorkConfig) -> Report {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(3))
        .build()
        .ok();
    let mut servers = Vec::new();
    for entry in &cfg.local_servers {
        let Some((name, url)) = local::parse_server(entry) else {
            continue;
        };
        let models = match &client {
            Some(c) => match c.get(format!("{url}/api/tags")).send().await {
                Ok(r) if r.status().is_success() => r
                    .json::<serde_json::Value>()
                    .await
                    .map(|v| {
                        v["models"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(|m| m["name"].as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default()
                    })
                    .map_err(|e| e.to_string()),
                Ok(r) => Err(format!("HTTP {}", r.status())),
                Err(e) => Err(if e.is_connect() {
                    "not answering".to_string()
                } else {
                    "timeout".to_string()
                }),
            },
            None => Err("no HTTP client".into()),
        };
        servers.push(Server { name, url, models });
    }
    let acp_path = cfg.acp_command_name().and_then(|c| which::which(c).ok());
    let index = knowledge::Index::from(cfg);
    let kludge = match &index.source {
        crate::work::kludge_cli::Source::None => None,
        crate::work::kludge_cli::Source::Encrypted(_) => Some(Kludge {
            repos: Err(index.source.describe()),
            source: index.source,
        }),
        _ => {
            let repos = tokio::task::spawn_blocking(move || index.roots().map(|r| r.len()))
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))
                .map_err(|e| e.to_string());
            Some(Kludge {
                source: crate::work::kludge_cli::Source::from(cfg),
                repos,
            })
        }
    };
    Report {
        servers,
        acp: cfg.agent_command.clone(),
        acp_path,
        kludge,
        agent: cfg.agent.clone(),
    }
}

/// The decision for *work: agent* given what is there. Only `auto` is
/// ever changed.
pub fn verdict(r: &Report) -> Verdict {
    let acp = r.acp.join(" ");
    match r.agent.as_str() {
        "auto" => match (r.any_server(), r.has_acp()) {
            (false, true) => Verdict::Set(
                "acp".into(),
                format!("no local model server answers and {acp} is on PATH"),
            ),
            (true, false) => Verdict::Set(
                "local".into(),
                format!("a local model server answers and {acp} is not on PATH"),
            ),
            (true, true) => Verdict::Keep(
                "a local server answers and the ACP command is there: auto tries the server first"
                    .into(),
            ),
            (false, false) => Verdict::Keep(format!(
                "nothing found: no local server answers and {acp} is not on PATH (install one, \
                 or set work: agent command in Settings)"
            )),
        },
        "acp" if !r.has_acp() => Verdict::Keep(format!(
            "set to acp but {acp} is not on PATH: install it or set work: agent command"
        )),
        "acp" => Verdict::Keep(format!("acp: {acp} is on PATH")),
        "local" if !r.any_server() => Verdict::Keep(
            "set to local but no local model server answers: start one, or set work: agent to acp"
                .into(),
        ),
        "local" => Verdict::Keep("local: a server answers".into()),
        other => Verdict::Keep(format!("`{other}` is not auto, local or acp")),
    }
}

/// The report as lines for the terminal.
pub fn lines(r: &Report, v: &Verdict, applied: bool) -> Vec<String> {
    let mut out = vec!["local model servers".to_string()];
    if r.servers.is_empty() {
        out.push("  (none set: Settings → work: local servers)".into());
    }
    for s in &r.servers {
        out.push(format!(
            "  {:<10} {:<28} {}",
            s.name,
            s.url,
            match &s.models {
                Ok(m) if m.is_empty() => "answers, no models pulled".to_string(),
                Ok(m) => format!("{} model(s)", m.len()),
                Err(e) => e.clone(),
            }
        ));
    }
    out.push(format!(
        "acp command   {:<28} {}",
        r.acp.join(" "),
        match &r.acp_path {
            Some(p) => p.display().to_string(),
            None => "not on PATH".into(),
        }
    ));
    out.push(match &r.kludge {
        Some(k) => k.line(),
        None => "kludge store  none (fine: nothing needs it)".into(),
    });
    out.push(format!("work: agent   {}", r.agent));
    match v {
        Verdict::Keep(why) => out.push(format!("→ {why}")),
        Verdict::Set(to, why) if applied => out.push(format!("→ {why}; work: agent = {to} (set)")),
        Verdict::Set(to, why) => out.push(format!(
            "→ {why}; `issei doctor --apply` sets work: agent = {to}"
        )),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(agent: &str, server: bool, acp: bool) -> Report {
        Report {
            servers: vec![Server {
                name: "ollama".into(),
                url: "http://127.0.0.1:11434".into(),
                models: if server {
                    Ok(vec!["qwen3-coder".into()])
                } else {
                    Err("not answering".into())
                },
            }],
            acp: vec!["copilot".into(), "--acp".into()],
            acp_path: acp.then(|| PathBuf::from("/usr/local/bin/copilot")),
            kludge: None,
            agent: agent.into(),
        }
    }

    #[test]
    fn auto_is_pinned_only_when_one_kind_exists() {
        assert_eq!(
            verdict(&r("auto", false, true)),
            Verdict::Set(
                "acp".into(),
                "no local model server answers and copilot --acp is on PATH".into()
            )
        );
        assert!(matches!(verdict(&r("auto", true, false)), Verdict::Set(s, _) if s == "local"));
        assert!(matches!(verdict(&r("auto", true, true)), Verdict::Keep(_)));
        assert!(
            matches!(verdict(&r("auto", false, false)), Verdict::Keep(w) if w.contains("nothing found"))
        );
        // Explicit settings are checked, never changed.
        assert!(
            matches!(verdict(&r("acp", false, false)), Verdict::Keep(w) if w.contains("not on PATH"))
        );
        assert!(
            matches!(verdict(&r("acp", false, true)), Verdict::Keep(w) if w.starts_with("acp:"))
        );
        assert!(
            matches!(verdict(&r("local", false, true)), Verdict::Keep(w) if w.contains("no local model server"))
        );
        assert!(
            matches!(verdict(&r("local", true, true)), Verdict::Keep(w) if w.starts_with("local:"))
        );
    }

    #[test]
    fn the_lines_say_what_was_found_and_done() {
        let rep = r("auto", false, true);
        let v = verdict(&rep);
        let l = lines(&rep, &v, true).join("\n");
        assert!(
            l.contains("ollama     http://127.0.0.1:11434       not answering"),
            "{l}"
        );
        assert!(
            l.contains("acp command   copilot --acp                /usr/local/bin/copilot"),
            "{l}"
        );
        assert!(l.contains("kludge store  none"), "{l}");
        assert!(l.ends_with("work: agent = acp (set)"), "{l}");
        let l = lines(&rep, &v, false).join("\n");
        assert!(
            l.contains("`issei doctor --apply` sets work: agent = acp"),
            "{l}"
        );
    }
}
