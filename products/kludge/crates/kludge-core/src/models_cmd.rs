//! `kludge models` subcommand. Two operations:
//!
//! - `kludge models list` — pretty-print configured `[[agents]]` with
//!   their `default_model` / `fallback_model` / `models[]` entries.
//! - `kludge models refresh <agent>` — query the agent's models
//!   endpoint and print discovered ids in a copy-paste-ready TOML
//!   `models = [...]` block. The user pastes the ids they want into
//!   the `config` document and edits multipliers/tiers/aliases
//!   manually — discovery doesn't overwrite the config file because
//!   the cost metadata is human knowledge, not an API field.

use std::time::Duration;

use color_eyre::eyre::eyre;
use kludge_config::{AgentConfig, NetworkConfig};

pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = &args[args.len().min(1)..];
    match sub {
        "list" => list_models(),
        "refresh" => match rest.first() {
            Some(name) => refresh_models(rt, name),
            None => Err(eyre!("usage: kludge models refresh <agent>")),
        },
        "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => Err(eyre!("models: unknown subcommand {other:?}")),
    }
}

fn print_help() {
    eprintln!(
        "kludge models - inspect / discover per-agent model lists\n\
         \n\
         USAGE:\n  \
             kludge models list                Show every agent's models[] + default/fallback.\n  \
             kludge models refresh <agent>     Query the agent and print discovered model ids\n  \
                                               in a paste-ready TOML block. Multipliers / tiers /\n  \
                                               aliases are NOT inferred - fill those in by hand.\n\
         \n\
         Endpoints queried per kind:\n  \
             ollama         GET {{endpoint}}/api/tags\n  \
             azure-oauth    GET {{endpoint}}/models?api-version={{AZURE_API_VERSION}}\n  \
             other          (refresh not implemented)\n"
    );
}

fn list_models() -> color_eyre::Result<()> {
    let (cfg, warn) = crate::config_cmd::cli_config()?;
    if let Some(w) = warn {
        eprintln!("models: config warning - {w}");
    }
    if cfg.agents.is_empty() {
        println!("(no agents configured)");
        return Ok(());
    }
    for agent in &cfg.agents {
        println!("{} ({})", agent.name, agent.kind);
        if let Some(d) = agent.effective_default_model() {
            println!("  default:  {d}");
        }
        if let Some(f) = agent.fallback_model.as_ref().filter(|s| !s.is_empty()) {
            println!("  fallback: {f}");
        }
        let cap = agent.policy.max_multiplier;
        if cap > 0.0 {
            println!("  policy:   max_multiplier = {cap:.1}x");
        }
        if agent.models.is_empty() {
            println!("  models:   (none - using `model = \"...\"` directly)");
        } else {
            println!("  models:");
            let id_width = agent
                .models
                .iter()
                .map(|m| m.id.len())
                .max()
                .unwrap_or(0);
            let tier_width = agent
                .models
                .iter()
                .map(|m| m.tier.len())
                .max()
                .unwrap_or(0);
            for m in &agent.models {
                let aliases = if m.aliases.is_empty() {
                    String::new()
                } else {
                    format!("  aliases: {}", m.aliases.join(", "))
                };
                let confirm = if m.confirm { "  (confirm)" } else { "" };
                println!(
                    "    {:id_width$}  {:tier_width$}  {:>4.1}x{}{}",
                    m.id, m.tier, m.multiplier, aliases, confirm,
                );
            }
        }
        println!();
    }
    Ok(())
}

fn refresh_models(rt: tokio::runtime::Handle, name: &str) -> color_eyre::Result<()> {
    let (cfg, warn) = crate::config_cmd::cli_config()?;
    if let Some(w) = warn {
        eprintln!("models: config warning - {w}");
    }
    let agent = cfg
        .agent(name)
        .ok_or_else(|| eyre!("unknown agent: {name}"))?;
    let effective_net = cfg.network.overlay(&NetworkConfig::default());
    let discovered = rt
        .block_on(discover(agent, &effective_net))
        .map_err(|e| eyre!("refresh {name}: {e}"))?;
    if discovered.is_empty() {
        println!("(no models returned by {name})");
        return Ok(());
    }
    println!("# discovered for agent `{name}` - paste into [[agents]] and edit:");
    println!("models = [");
    for id in &discovered {
        println!("  {{ id = \"{id}\", multiplier = 1.0, tier = \"standard\" }},");
    }
    println!("]");
    Ok(())
}

async fn discover(agent: &AgentConfig, net: &NetworkConfig) -> Result<Vec<String>, String> {
    let endpoint = agent
        .endpoint
        .clone()
        .ok_or_else(|| "agent has no `endpoint`".to_string())?;
    let base = endpoint.trim_end_matches('/');
    let mut b = reqwest::Client::builder().timeout(Duration::from_millis(
        if net.timeout_ms != 0 {
            net.timeout_ms
        } else {
            30_000
        },
    ));
    if !net.proxy.is_empty() {
        b = b.proxy(reqwest::Proxy::all(&net.proxy).map_err(|e| e.to_string())?);
    }
    if !net.ca_bundle.is_empty() {
        let pem = std::fs::read(&net.ca_bundle).map_err(|e| e.to_string())?;
        let cert =
            reqwest::Certificate::from_pem(&pem).map_err(|e| e.to_string())?;
        b = b.add_root_certificate(cert);
    }
    let client = b.build().map_err(|e| e.to_string())?;

    match agent.kind.as_str() {
        "ollama" => {
            let url = format!("{base}/api/tags");
            let resp: serde_json::Value = client
                .get(url)
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            Ok(resp
                .get("models")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.get("name").and_then(|n| n.as_str()).map(String::from))
                        .collect()
                })
                .unwrap_or_default())
        }
        "azure-oauth" => {
            let api_version = agent
                .env
                .get("AZURE_API_VERSION")
                .cloned()
                .unwrap_or_else(|| "2024-10-21".into());
            let url = format!("{base}/models?api-version={api_version}");
            // A bearer token never crosses the network in the clear.
            if let Some(why) = kludge_config::token_over_plain_http(&url) {
                return Err(why);
            }
            let token_env = agent
                .env
                .get("AZURE_TOKEN_ENV")
                .cloned()
                .unwrap_or_else(|| "AZURE_GW_TOKEN".into());
            let token = std::env::var(&token_env).unwrap_or_default();
            if token.is_empty() {
                return Err(format!("${token_env} is unset"));
            }
            let resp: serde_json::Value = client
                .get(url)
                .bearer_auth(token)
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            // Azure returns either { data: [{id}] } (OpenAI shape) or
            // { value: [{id}] } (Azure-management shape). Try both.
            let from = resp
                .get("data")
                .or_else(|| resp.get("value"))
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            Ok(from
                .iter()
                .filter_map(|m| m.get("id").and_then(|n| n.as_str()).map(String::from))
                .collect())
        }
        other => Err(format!("refresh not implemented for kind `{other}`")),
    }
}
