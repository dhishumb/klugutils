// pyre-ai CLI — runs as the command of a pyre sidecar pane.
//
// Usage:
//   pyre-ai                         # use [ai].default from config
//   pyre-ai --provider claude       # override provider name (must be in config)
//   pyre-ai --seed-from-stdin       # consume stdin up to EOT as first prompt,
//                                     then switch to interactive REPL
//   pyre-ai --once "prompt here"    # non-interactive: stream answer then exit
//
// The pyre GUI invokes this with no flags by default; advanced flows go
// through env vars (`PYRE_AI_PROVIDER`, `PYRE_AI_SEED`).

use anyhow::{Context, Result};
use tracing_subscriber::EnvFilter;

use pyre_ai::{AiConfig, repl};

#[derive(Debug, Default)]
struct Args {
    provider: Option<String>,
    profile: Option<String>,
    seed: Option<String>,
    once: Option<String>,
    system: Option<String>,
    config_path: Option<std::path::PathBuf>,
    help: bool,
    list_models: bool,
    model: Option<String>,
}

fn parse_args() -> Result<Args> {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--provider" | "-p" => {
                a.provider = Some(it.next().context("--provider needs a value")?);
            }
            "--profile" => {
                a.profile = Some(it.next().context("--profile needs a value")?);
            }
            "--seed" => {
                a.seed = Some(it.next().context("--seed needs a value")?);
            }
            "--system" => {
                a.system = Some(it.next().context("--system needs a value")?);
            }
            "--once" => {
                a.once = Some(it.next().context("--once needs a value")?);
            }
            "--config" => {
                a.config_path = Some(std::path::PathBuf::from(
                    it.next().context("--config needs a path")?,
                ));
            }
            "--model" | "-m" => {
                a.model = Some(it.next().context("--model needs a value")?);
            }
            "--list-models" => a.list_models = true,
            "--help" | "-h" => a.help = true,
            "--version" | "-V" => {
                println!("pyre-ai {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => anyhow::bail!("unknown flag: {other}"),
        }
    }
    // Env fallbacks (so the GUI can wire context without futzing with
    // argv quoting).
    if a.provider.is_none()
        && let Ok(v) = std::env::var("PYRE_AI_PROVIDER")
        && !v.is_empty()
    {
        a.provider = Some(v);
    }
    if a.seed.is_none()
        && let Ok(v) = std::env::var("PYRE_AI_SEED")
        && !v.is_empty()
    {
        a.seed = Some(v);
    }
    Ok(a)
}

fn print_help() {
    println!("pyre-ai — AI chat REPL designed to run inside a pyre pane");
    println!();
    println!("USAGE:");
    println!("  pyre-ai [--provider <name>] [--profile <name>] [--model <name>]");
    println!("           [--seed <text>] [--system <text>]");
    println!("  pyre-ai --once \"<prompt>\"           one-shot, prints answer + exits");
    println!("  pyre-ai --list-models               list models the provider has installed");
    println!();
    println!("PROFILES:");
    println!("  Profiles let one config serve multiple environments (home, work, …)");
    println!("  by routing the default provider differently. Active profile picked by:");
    println!("    1. --profile <name>");
    println!("    2. PYRE_AI_PROFILE env var");
    println!("    3. [ai].default_profile in the config");
    println!();
    println!("CONFIG (~/.pyre/config.toml):");
    println!("  [ai]");
    println!("  default_profile = \"home\"");
    println!();
    println!("  [ai.profiles.home]");
    println!("  default = \"claude\"");
    println!();
    println!("  [ai.profiles.work]");
    println!("  default = \"copilot\"");
    println!();
    println!("  [ai.providers.ollama]   kind = \"ollama\"");
    println!(
        "  [ai.providers.claude]   kind = \"anthropic\"   api_key_env = \"ANTHROPIC_API_KEY\""
    );
    println!("  [ai.providers.copilot]  kind = \"copilot\"     model = \"gpt-4o-mini\"");
    println!(
        "  [ai.providers.gateway]  kind = \"openai\"      url = \"https://gateway.example.com/v1\""
    );
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            // Quiet by default — the pane shows the AI output, not log spam.
            EnvFilter::new("warn,pyre_ai=info")
        }))
        .with_writer(std::io::stderr)
        .init();

    let args = parse_args()?;
    if args.help {
        print_help();
        return Ok(());
    }

    let path = args
        .config_path
        .clone()
        .unwrap_or_else(AiConfig::default_path);
    let cfg = AiConfig::load(&path)?;
    let (name, profile, mut provider) =
        cfg.pick(args.provider.as_deref(), args.profile.as_deref())?;

    // `--model foo` overrides the configured model on the fly.
    // Useful for one-shot tests against a specific model without
    // editing config.
    if let Some(m) = args.model.as_deref() {
        *provider.model_mut() = m.to_string();
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build tokio runtime")?;

    if args.list_models {
        return rt.block_on(list_models(provider));
    }

    // System-prompt precedence: explicit `--system` flag wins, then
    // `PYRE_AI_SYSTEM_PROMPT` env var (so the GUI can override per
    // pane without futzing with argv quoting), then the built-in
    // pyre-aware default.
    let system = args
        .system
        .or_else(|| {
            std::env::var("PYRE_AI_SYSTEM_PROMPT")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| Some(pyre_ai::DEFAULT_SYSTEM_PROMPT.to_string()))
        // The GUI writes the live key bindings + palette commands next
        // to the terminal context; append them so "what's the key for
        // X?" is answered from the user's actual keymap.
        .map(|s| pyre_ai::system_prompt_with_reference(&s));

    if let Some(once) = args.once {
        return rt.block_on(run_once(provider, name, once, system));
    }
    // Encode the active profile into the displayed provider name so
    // the REPL banner shows e.g. `claude (home)` — useful confirmation
    // when the user runs `--profile work` and wants to see they got
    // the right one.
    let label = match profile {
        Some(p) => format!("{name} · profile {p}"),
        None => name,
    };
    rt.block_on(repl::run(provider, label, system, args.seed))
}

/// `--list-models` — print whatever models the provider exposes via
/// its discovery endpoint. Only Ollama has one of those right now; the
/// commercial providers don't ship a "what's available?" call we can
/// use without per-model permissions, so for those we just echo the
/// configured model.
async fn list_models(provider: pyre_ai::Provider) -> Result<()> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("pyre-ai/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("build http client")?;
    provider.ensure_aalpaca(&client).await?;
    match &provider {
        pyre_ai::Provider::Ollama { url, .. } | pyre_ai::Provider::Aalpaca { url, .. } => {
            let names =
                pyre_ai::Provider::list_ollama_models_with(&client, url, &provider.headers())
                    .await?;
            if names.is_empty() {
                println!("(no models installed; try `ollama pull llama3.2`)");
            } else {
                for n in names {
                    println!("{n}");
                }
            }
        }
        pyre_ai::Provider::Anthropic { model, .. }
        | pyre_ai::Provider::Openai { model, .. }
        | pyre_ai::Provider::Copilot { model, .. } => {
            // No first-party "/models" endpoint for these — Copilot
            // exposes one but it requires the same session-token
            // dance as a real request. Worth wiring later; for now
            // just echo the configured name.
            println!("{model}");
        }
    }
    Ok(())
}

async fn run_once(
    mut provider: pyre_ai::Provider,
    _name: String,
    prompt: String,
    system: Option<String>,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("pyre-ai/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("build http client")?;
    let _ = provider.resolve_model(&client).await?;
    let mut messages = Vec::new();
    if let Some(s) = system {
        messages.push(pyre_ai::Message::system(s));
    }
    messages.push(pyre_ai::Message::user(prompt));
    let mut sink = repl::StdoutSink::new();
    provider.stream(&client, &messages, &mut sink).await
}
