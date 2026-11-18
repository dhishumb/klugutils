// Interactive REPL for the ply-ai pane.
//
// Runs on top of tokio + reqwest. Each iteration reads one prompt
// from stdin (potentially multi-line — a trailing backslash continues),
// streams the provider's response to stdout, and loops. The pane that
// owns this process is just a regular PTY pane in ply, so we render
// using basic ANSI escapes that the ply-term renderer already
// supports — no custom integration.

use anyhow::{Context, Result};
use std::io::Write;
use tokio::io::AsyncBufReadExt;

use crate::history::Persist;
use crate::{Message, Provider, TokenSink};

/// Plain stdout sink: writes each token as it arrives + flushes so the
/// pane renders the partial line immediately. `done()` emits the
/// trailing newline + a divider so consecutive answers stay readable.
pub struct StdoutSink {
    buf: std::io::Stdout,
}

impl StdoutSink {
    pub fn new() -> Self {
        Self {
            buf: std::io::stdout(),
        }
    }
}

impl Default for StdoutSink {
    fn default() -> Self {
        Self::new()
    }
}

impl TokenSink for StdoutSink {
    fn token(&mut self, s: &str) -> Result<()> {
        // SAFETY: stdout is line-buffered when attached to a TTY; force a
        // flush after each token so the user sees the stream rather than
        // waiting for an end-of-line. Write to a locked handle so the
        // chunk lands atomically — important when the response contains
        // newlines mid-token.
        let mut h = self.buf.lock();
        h.write_all(s.as_bytes()).context("stdout write")?;
        h.flush().context("stdout flush")?;
        Ok(())
    }
    fn done(&mut self) -> Result<()> {
        let mut h = self.buf.lock();
        writeln!(h).context("stdout newline")?;
        h.flush().context("stdout flush")?;
        Ok(())
    }
}

/// Strip ANSI escapes from a string. We use it on prompts that arrive
/// via stdin so a stray escape (e.g. from a paste of colored output)
/// doesn't pollute the provider's view of the user's intent.
pub fn strip_ansi(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            // CSI: skip until a final byte in 0x40..=0x7e.
            i += 2;
            while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                i += 1;
            }
            i += 1;
        } else if bytes[i] == 0x1b {
            i += 1; // bare ESC
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

/// ANSI colour helpers — kept minimal so the binary doesn't pull a
/// styling crate. The renderer interprets these the same way Ghostty
/// / iTerm do.
mod ansi {
    pub const RESET: &str = "\x1b[0m";
    pub const DIM: &str = "\x1b[2m";
    pub const BOLD: &str = "\x1b[1m";
    pub const ORANGE: &str = "\x1b[38;2;255;158;100m"; // matches ply ember
    pub const CYAN: &str = "\x1b[38;2;125;207;255m";
}

/// Run the REPL loop until stdin closes. `system` is an optional
/// system prompt that primes the first turn; `seed` is optional context
/// (e.g. the selection that was passed in via the ply keybind) sent with
/// the first turn; `ask`, when set, IS that first turn, sent without
/// waiting for the user (ply's `fix last`).
pub async fn run(
    provider: Provider,
    provider_name: String,
    system: Option<String>,
    seed: Option<String>,
    ask: Option<String>,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("ply-ai/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("build http client")?;

    // Resolve a missing Ollama model from the server's installed list
    // BEFORE printing the banner so the label is accurate. Surfaces a
    // clear "is ollama running?" error rather than a cryptic stream
    // failure on the first prompt.
    let mut provider = provider;
    let available_models = provider.resolve_model(&client).await?;

    // Decide whether to persist history. The GUI sets `PLY_AI_SESSION`
    // when it spawns the sidecar so multiple ply sessions don't share
    // a chat thread; running `ply-ai` directly from a shell with no
    // env var keeps history in-memory only (no surprise files).
    let persist = match std::env::var("PLY_AI_SESSION") {
        Ok(s) if !s.trim().is_empty() => Persist::enabled(s.trim()),
        _ => Persist::disabled(),
    };

    // Load any prior turns so the AI sidecar resumes the conversation
    // when the user toggles it open again.
    let mut messages: Vec<Message> = Vec::new();
    if let Some(s) = system {
        messages.push(Message::system(s));
    }
    let mut loaded_turns = 0usize;
    if persist.enabled {
        let prior = crate::history::load(&persist.path);
        loaded_turns = prior.iter().filter(|m| m.role != "system").count();
        messages.extend(prior);
    }

    // Banner — visible the moment the pane opens so the user knows
    // which provider/model is wired up.
    {
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "{bold}{orange}ply-ai{reset} {dim}— {label} ({provider_name}){reset}",
            bold = ansi::BOLD,
            orange = ansi::ORANGE,
            reset = ansi::RESET,
            dim = ansi::DIM,
            label = provider.label(),
        )?;
        if let Some(models) = available_models.as_ref()
            && models.len() > 1
        {
            writeln!(
                out,
                "{dim}available: {list}  ·  override with [ai.providers.<name>].model or `/models`{reset}",
                dim = ansi::DIM,
                reset = ansi::RESET,
                list = models.join(", "),
            )?;
        }
        if loaded_turns > 0 {
            writeln!(
                out,
                "{dim}resumed — {n} prior turn{plural} loaded from session history{reset}",
                dim = ansi::DIM,
                reset = ansi::RESET,
                n = loaded_turns,
                plural = if loaded_turns == 1 { "" } else { "s" },
            )?;
        }
        writeln!(
            out,
            "{dim}type a prompt and press Enter. `/q` to exit · `/reset` clears history · `/models` switches model.{reset}",
            dim = ansi::DIM,
            reset = ansi::RESET,
        )?;
        writeln!(out)?;
        out.flush()?;
    }

    let mut stdin = tokio::io::BufReader::new(tokio::io::stdin()).lines();

    // Terminal context: the GUI keeps `PLY_AI_CONTEXT` fresh with the
    // origin pane's cwd, last command result and screen. Sent with every
    // turn (not stored in history) unless the user turns it off.
    let context_path = std::env::var_os("PLY_AI_CONTEXT").map(std::path::PathBuf::from);
    let mut context_on = context_path.is_some();
    if context_path.is_some() {
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "{dim}terminal context on — `/ctx` shows it, `/ctx off` stops sending it · `/paste` types the last code block into the pane, `/run` runs it{reset}",
            dim = ansi::DIM,
            reset = ansi::RESET,
        )?;
        out.flush()?;
    }

    // A seed (selection passed in by the GUI's ⌘i chord) is NOT a
    // question — it's context the user wants to ask ABOUT. Stash it
    // and echo a visible "selection captured" block; we'll prepend
    // it to whatever the user actually types as their first prompt
    // (or to `ask`, when the GUI sent the question too).
    let mut ask = ask.filter(|a| !a.trim().is_empty());
    let context_label = if ask.is_some() {
        "Context"
    } else {
        "Selected text"
    };
    let mut pending_context: Option<String> = match seed {
        Some(s) => {
            let cleaned = strip_ansi(s.trim());
            if cleaned.is_empty() {
                None
            } else {
                print_captured_selection(&cleaned, ask.is_some())?;
                Some(cleaned)
            }
        }
        None => None,
    };

    loop {
        print_prompt(&provider_name)?;
        // A queued ask is typed for the user: echo it after the prompt so
        // the pane reads as if they had, then take the normal path.
        let line = if let Some(q) = ask.take() {
            let mut out = std::io::stdout().lock();
            writeln!(out, "{q}")?;
            out.flush()?;
            q
        } else {
            match stdin.next_line().await? {
                Some(l) => l,
                None => {
                    // Ctrl-D — print a friendly goodbye so the pane doesn't
                    // just blank out.
                    writeln!(
                        std::io::stdout(),
                        "\n{dim}bye{reset}",
                        dim = ansi::DIM,
                        reset = ansi::RESET
                    )?;
                    break;
                }
            }
        };
        let line = strip_ansi(&line);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Slash and colon are both accepted command prefixes — `/` matches
        // most chat UI conventions and the user asked for it, `:` keeps
        // working for muscle memory from earlier versions.
        let cmd = trimmed
            .strip_prefix('/')
            .or_else(|| trimmed.strip_prefix(':'));
        if let Some(cmd) = cmd {
            let (head, rest) = match cmd.split_once(char::is_whitespace) {
                Some((h, r)) => (h, r.trim()),
                None => (cmd, ""),
            };
            match head {
                "q" | "quit" | "exit" => break,
                "reset" => {
                    messages.retain(|m| m.role == "system");
                    persist.clear();
                    let mut out = std::io::stdout().lock();
                    writeln!(
                        out,
                        "{dim}history cleared{reset}",
                        dim = ansi::DIM,
                        reset = ansi::RESET
                    )?;
                    out.flush()?;
                    continue;
                }
                "models" => {
                    if let Err(e) = select_model(&client, &mut provider, &mut stdin, rest).await {
                        let mut out = std::io::stdout().lock();
                        writeln!(
                            out,
                            "{bold}models error:{reset} {e:#}",
                            bold = ansi::BOLD,
                            reset = ansi::RESET
                        )?;
                        out.flush()?;
                    }
                    continue;
                }
                "ctx" | "context" => {
                    let mut out = std::io::stdout().lock();
                    match rest {
                        "off" => {
                            context_on = false;
                            writeln!(
                                out,
                                "{dim}terminal context off{reset}",
                                dim = ansi::DIM,
                                reset = ansi::RESET
                            )?;
                        }
                        "on" => {
                            context_on = context_path.is_some();
                            writeln!(
                                out,
                                "{dim}terminal context {}{reset}",
                                if context_on {
                                    "on"
                                } else {
                                    "unavailable (not launched from a pane)"
                                },
                                dim = ansi::DIM,
                                reset = ansi::RESET
                            )?;
                        }
                        // Show what a turn would send, redaction included.
                        _ => match read_context(context_path.as_deref(), context_on) {
                            Some(c) => {
                                let (c, n) = if provider.is_local() {
                                    (c, 0)
                                } else {
                                    crate::redact::redact(&c)
                                };
                                writeln!(
                                    out,
                                    "{dim}{c}{reset}",
                                    dim = ansi::DIM,
                                    reset = ansi::RESET
                                )?;
                                print_redacted(n, &provider_name)?;
                            }
                            None => writeln!(
                                out,
                                "{dim}no terminal context{reset}",
                                dim = ansi::DIM,
                                reset = ansi::RESET
                            )?,
                        },
                    }
                    out.flush()?;
                    continue;
                }
                "paste" | "run" => {
                    let block = messages
                        .iter()
                        .rev()
                        .find(|m| m.role == "assistant")
                        .and_then(|m| last_code_block(&m.content));
                    let mut out = std::io::stdout().lock();
                    match block {
                        None => {
                            writeln!(
                                out,
                                "{dim}no code block in the last answer{reset}",
                                dim = ansi::DIM,
                                reset = ansi::RESET
                            )?;
                        }
                        Some(code) => {
                            let mut bytes = code.trim_end().to_string();
                            if head == "run" {
                                bytes.push('\n');
                            }
                            match send_to_origin_pane(bytes.into_bytes()).await {
                                Ok(()) => writeln!(
                                    out,
                                    "{dim}{} into the pane{reset}",
                                    if head == "run" { "ran" } else { "typed" },
                                    dim = ansi::DIM,
                                    reset = ansi::RESET
                                )?,
                                Err(e) => writeln!(
                                    out,
                                    "{bold}error:{reset} {e:#}",
                                    bold = ansi::BOLD,
                                    reset = ansi::RESET
                                )?,
                            }
                        }
                    }
                    out.flush()?;
                    continue;
                }
                "diff" => {
                    let block = messages
                        .iter()
                        .rev()
                        .find(|m| m.role == "assistant")
                        .and_then(|m| last_diff_block(&m.content));
                    let mut out = std::io::stdout().lock();
                    match block {
                        None => writeln!(
                            out,
                            "{dim}no diff in the last answer{reset}",
                            dim = ansi::DIM,
                            reset = ansi::RESET
                        )?,
                        Some(diff) => match open_diff_pane(&diff).await {
                            Ok(viewer) => writeln!(
                                out,
                                "{dim}opened in a {viewer} pane{reset}",
                                dim = ansi::DIM,
                                reset = ansi::RESET
                            )?,
                            Err(e) => writeln!(
                                out,
                                "{bold}error:{reset} {e:#}",
                                bold = ansi::BOLD,
                                reset = ansi::RESET
                            )?,
                        },
                    }
                    out.flush()?;
                    continue;
                }
                "help" | "?" => {
                    print_help_block()?;
                    continue;
                }
                "keys" | "keymap" => {
                    let mut out = std::io::stdout().lock();
                    match crate::keymap_reference() {
                        Some(r) => writeln!(out, "{r}")?,
                        None => writeln!(
                            out,
                            "{dim}no key reference (not launched from a ply pane){reset}",
                            dim = ansi::DIM,
                            reset = ansi::RESET
                        )?,
                    }
                    out.flush()?;
                    continue;
                }
                _ => {
                    let mut out = std::io::stdout().lock();
                    writeln!(
                        out,
                        "{dim}unknown command `/{head}` — try `/help`{reset}",
                        dim = ansi::DIM,
                        reset = ansi::RESET
                    )?;
                    out.flush()?;
                    continue;
                }
            }
        }
        // First user turn after a selection: prepend the seed as
        // labelled context so the model understands what the question
        // refers to. Subsequent turns see no extra wrapping.
        let content = match pending_context.take() {
            Some(ctx) => format!(
                "{context_label}:\n```\n{ctx}\n```\n\nQuestion: {q}",
                ctx = ctx,
                q = trimmed,
            ),
            None => trimmed.to_string(),
        };
        let msg = Message::user(content);
        persist.append(&msg);
        messages.push(msg);
        let terminal_context = read_context(context_path.as_deref(), context_on);
        if let Err(e) = run_turn(
            &client,
            &provider,
            &provider_name,
            &mut messages,
            &persist,
            terminal_context,
        )
        .await
        {
            // Pop the failed user turn so the next attempt isn't built
            // on a half-complete exchange. (We persisted it already —
            // strip the trailing one off disk too via a no-op approach:
            // on the next successful turn the file appends past it,
            // which is fine. We accept that the bad turn lingers in
            // history rather than mid-file truncating.)
            messages.pop();
            let mut out = std::io::stdout().lock();
            writeln!(
                out,
                "\n{bold}error:{reset} {e:#}",
                bold = ansi::BOLD,
                reset = ansi::RESET
            )?;
            out.flush()?;
        }
    }
    Ok(())
}

/// Print the inline help shown by `/help`. Listing commands here keeps
/// the source of truth next to the dispatcher above.
fn print_help_block() -> Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "{dim}commands:{reset}",
        dim = ansi::DIM,
        reset = ansi::RESET
    )?;
    for (k, v) in [
        (
            "/models",
            "list installed models, then pick one by number or name",
        ),
        (
            "/reset",
            "clear chat history (also wipes the on-disk session log)",
        ),
        (
            "/ctx [on|off]",
            "show / toggle the terminal context sent with each turn",
        ),
        (
            "/paste",
            "type the last answer's code block into the pane (no Enter)",
        ),
        ("/run", "same, and press Enter"),
        (
            "/keys",
            "print ply's current key bindings and palette commands",
        ),
        (
            "/diff",
            "open the last answer's diff in a viewer pane (delta / bat / less)",
        ),
        ("/q · /quit", "exit the AI pane"),
        ("/help", "this list"),
    ] {
        writeln!(
            out,
            "  {bold}{k:<14}{reset} {dim}{v}{reset}",
            bold = ansi::BOLD,
            k = k,
            reset = ansi::RESET,
            dim = ansi::DIM,
            v = v,
        )?;
    }
    out.flush()?;
    Ok(())
}

/// `/models` — list Ollama models, prompt for a choice, and update the
/// active provider. For non-Ollama providers we can't enumerate
/// remotely without per-model auth, so we just print a hint.
async fn select_model(
    client: &reqwest::Client,
    provider: &mut Provider,
    stdin: &mut tokio::io::Lines<tokio::io::BufReader<tokio::io::Stdin>>,
    arg: &str,
) -> Result<()> {
    let headers = provider.headers();
    let (url, current) = match provider {
        Provider::Ollama { url, model } | Provider::Aalpaca { url, model, .. } => {
            (url.clone(), model.clone())
        }
        Provider::Anthropic { model, .. }
        | Provider::Openai { model, .. }
        | Provider::Copilot { model, .. } => {
            let mut out = std::io::stdout().lock();
            writeln!(
                out,
                "{dim}/models: current is `{model}` — switch by relaunching with `--model <name>`, or edit [ai.providers.<name>].model{reset}",
                dim = ansi::DIM,
                reset = ansi::RESET,
            )?;
            out.flush()?;
            return Ok(());
        }
    };
    let names = Provider::list_ollama_models_with(client, &url, &headers).await?;
    if names.is_empty() {
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "{dim}(no models installed; try `ollama pull llama3.2`){reset}",
            dim = ansi::DIM,
            reset = ansi::RESET,
        )?;
        out.flush()?;
        return Ok(());
    }

    // `/models <name>` shortcut: skip the picker UI and switch
    // immediately if the argument matches.
    if !arg.is_empty()
        && let Some(matched) = match_model(&names, arg)
    {
        set_ollama_model(provider, matched.clone());
        print_switched(&matched)?;
        return Ok(());
    }
    // Fall through and show the picker — the typed arg wasn't a
    // valid match, but the user clearly wants the picker open.

    {
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "{bold}{orange}ollama models{reset}",
            bold = ansi::BOLD,
            orange = ansi::ORANGE,
            reset = ansi::RESET,
        )?;
        for (i, n) in names.iter().enumerate() {
            let marker = if *n == current { "*" } else { " " };
            writeln!(
                out,
                "  {marker} {idx:>2}) {n}",
                marker = marker,
                idx = i + 1,
                n = n,
            )?;
        }
        write!(
            out,
            "{dim}pick a number or name (Enter cancels): {reset}",
            dim = ansi::DIM,
            reset = ansi::RESET,
        )?;
        out.flush()?;
    }
    let line = stdin.next_line().await?;
    let Some(line) = line else { return Ok(()) };
    let pick = strip_ansi(line.trim());
    if pick.is_empty() {
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "{dim}(cancelled){reset}",
            dim = ansi::DIM,
            reset = ansi::RESET
        )?;
        out.flush()?;
        return Ok(());
    }
    let chosen = if let Ok(n) = pick.parse::<usize>() {
        names.get(n.checked_sub(1).unwrap_or(usize::MAX)).cloned()
    } else {
        match_model(&names, &pick)
    };
    match chosen {
        Some(name) => {
            set_ollama_model(provider, name.clone());
            print_switched(&name)?;
        }
        None => {
            let mut out = std::io::stdout().lock();
            writeln!(
                out,
                "{dim}no model matches {pick:?} — staying on {current}{reset}",
                dim = ansi::DIM,
                reset = ansi::RESET,
                pick = pick,
                current = current,
            )?;
            out.flush()?;
        }
    }
    Ok(())
}

/// Case-insensitive name lookup with substring fallback. Lets the user
/// type `mistral` instead of `mistral-medium-3.5:128b-q4_K_M`.
fn match_model(names: &[String], query: &str) -> Option<String> {
    if let Some(exact) = names.iter().find(|n| n.eq_ignore_ascii_case(query)) {
        return Some(exact.clone());
    }
    let q = query.to_ascii_lowercase();
    let mut hits = names.iter().filter(|n| n.to_ascii_lowercase().contains(&q));
    let first = hits.next()?.clone();
    if hits.next().is_some() {
        // Ambiguous — refuse rather than guess wrong.
        return None;
    }
    Some(first)
}

fn set_ollama_model(provider: &mut Provider, name: String) {
    if matches!(provider, Provider::Ollama { .. } | Provider::Aalpaca { .. }) {
        *provider.model_mut() = name;
    }
}

fn print_switched(name: &str) -> Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "{bold}{orange}→ switched to {name}{reset}",
        bold = ansi::BOLD,
        orange = ansi::ORANGE,
        reset = ansi::RESET,
        name = name,
    )?;
    out.flush()?;
    Ok(())
}

fn print_prompt(_provider_name: &str) -> Result<()> {
    let mut out = std::io::stdout().lock();
    write!(
        out,
        "{bold}{cyan}you{reset} {dim}>{reset} ",
        bold = ansi::BOLD,
        cyan = ansi::CYAN,
        reset = ansi::RESET,
        dim = ansi::DIM,
    )?;
    out.flush()?;
    Ok(())
}

/// Echo a captured selection at the top of the pane so the user sees
/// exactly what's been packaged up as context. The selection IS NOT
/// submitted as a turn — the next prompt the user types (or the queued
/// ask, when `asking`) will be sent alongside it.
fn print_captured_selection(s: &str, asking: bool) -> Result<()> {
    let mut out = std::io::stdout().lock();
    let (what, then) = if asking {
        ("context captured", "sent with the request below")
    } else {
        ("selection captured", "ask a question about it below")
    };
    writeln!(
        out,
        "{bold}{orange}{what}{reset} {dim}— {then}{reset}",
        bold = ansi::BOLD,
        orange = ansi::ORANGE,
        reset = ansi::RESET,
        dim = ansi::DIM,
    )?;
    // Indent each line so the snippet is visually distinct from
    // surrounding chat. Truncate very long selections so a huge paste
    // doesn't blow out the pane — the model still gets the full text
    // on submission, this is just the visible echo.
    const MAX_LINES_ECHO: usize = 12;
    let lines: Vec<&str> = s.lines().collect();
    let head = lines.iter().take(MAX_LINES_ECHO);
    for line in head {
        writeln!(
            out,
            "{dim}  │ {line}{reset}",
            dim = ansi::DIM,
            reset = ansi::RESET,
            line = line
        )?;
    }
    if lines.len() > MAX_LINES_ECHO {
        writeln!(
            out,
            "{dim}  │ … {n} more line{plural} (full text included with your question){reset}",
            dim = ansi::DIM,
            reset = ansi::RESET,
            n = lines.len() - MAX_LINES_ECHO,
            plural = if lines.len() - MAX_LINES_ECHO == 1 {
                ""
            } else {
                "s"
            },
        )?;
    }
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

/// Read the GUI-maintained context file, if we're sending it.
fn read_context(path: Option<&std::path::Path>, on: bool) -> Option<String> {
    if !on {
        return None;
    }
    let text = std::fs::read_to_string(path?).ok()?;
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// Last fenced code block (```lang … ```) in an assistant reply.
fn last_code_block(text: &str) -> Option<String> {
    let mut blocks: Vec<String> = Vec::new();
    let mut cur: Option<String> = None;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            match cur.take() {
                Some(b) => blocks.push(b),
                None => cur = Some(String::new()),
            }
            continue;
        }
        if let Some(b) = cur.as_mut() {
            b.push_str(line);
            b.push('\n');
        }
    }
    blocks.pop()
}

/// Type bytes into the pane this sidecar was opened from, via the daemon
/// (`SendInputTo` doesn't attach, so nothing about the session changes).
async fn send_to_origin_pane(bytes: Vec<u8>) -> Result<()> {
    use ply_protocol::{
        ClientMsg, Hello, PROTOCOL_VERSION, PaneId, ServerMsg, read_frame, write_frame,
    };
    let session = std::env::var("PLY_AI_SESSION").context("PLY_AI_SESSION not set")?;
    let pane = std::env::var("PLY_AI_ORIGIN_PANE")
        .ok()
        .and_then(|p| p.parse::<u64>().ok())
        .map(PaneId);
    let path = daemon_socket_path();
    let stream = tokio::net::UnixStream::connect(&path)
        .await
        .with_context(|| format!("connect {path:?}"))?;
    let (mut r, mut w) = stream.into_split();
    write_frame(
        &mut w,
        &ClientMsg::Hello(Hello {
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: PROTOCOL_VERSION,
        }),
    )
    .await?;
    match read_frame::<_, ServerMsg>(&mut r).await? {
        ServerMsg::Hello(_) => {}
        other => anyhow::bail!("daemon handshake: {other:?}"),
    }
    write_frame(
        &mut w,
        &ClientMsg::SendInputTo {
            session,
            pane,
            bytes,
        },
    )
    .await?;
    match read_frame::<_, ServerMsg>(&mut r).await? {
        ServerMsg::Ack => Ok(()),
        ServerMsg::Error(e) => anyhow::bail!("{e}"),
        other => anyhow::bail!("unexpected reply: {other:?}"),
    }
}

/// The last fenced block that looks like a unified diff (```diff /
/// ```patch, or content with `@@` hunks or `diff --git`); else the last
/// code block at all.
fn last_diff_block(text: &str) -> Option<String> {
    let mut blocks: Vec<(String, String)> = Vec::new();
    let mut cur: Option<(String, String)> = None;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") {
            match cur.take() {
                Some(b) => blocks.push(b),
                None => {
                    cur = Some((
                        t.trim_start_matches('`').trim().to_lowercase(),
                        String::new(),
                    ))
                }
            }
            continue;
        }
        if let Some((_, b)) = cur.as_mut() {
            b.push_str(line);
            b.push('\n');
        }
    }
    let is_diff = |(lang, body): &(String, String)| {
        lang == "diff"
            || lang == "patch"
            || body.contains("\n@@ ")
            || body.starts_with("@@ ")
            || body.starts_with("diff --git")
            || (body.contains("\n--- ") && body.contains("\n+++ "))
            || (body.starts_with("--- ") && body.contains("\n+++ "))
    };
    blocks
        .iter()
        .rev()
        .find(|b| is_diff(b))
        .or_else(|| blocks.last())
        .map(|(_, b)| b.clone())
}

/// Write `diff` to `~/.ply/run/` and open it in a viewer pane next to
/// the origin pane, via the daemon (no attach). Returns the viewer used.
async fn open_diff_pane(diff: &str) -> Result<&'static str> {
    use ply_protocol::{
        ClientMsg, Hello, PROTOCOL_VERSION, PaneId, ServerMsg, SplitDir, read_frame, write_frame,
    };
    let session = std::env::var("PLY_AI_SESSION").context("PLY_AI_SESSION not set")?;
    let from = std::env::var("PLY_AI_ORIGIN_PANE")
        .ok()
        .and_then(|p| p.parse::<u64>().ok())
        .map(PaneId);
    let home = std::env::var_os("HOME").context("HOME not set")?;
    let dir = std::path::Path::new(&home).join(".ply").join("run");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("ai-diff-{}-{stamp}.patch", std::process::id()));
    ply_config::private::write(&path, diff)?;
    let src = ply_finder::diff::DiffSource::Patch(path.to_string_lossy().into_owned());
    let cmd = ply_finder::diff::viewer_argv(&src, false);
    let viewer = ply_finder::diff::viewer_name();

    let sock = daemon_socket_path();
    let stream = tokio::net::UnixStream::connect(&sock)
        .await
        .with_context(|| format!("connect {sock:?}"))?;
    let (mut r, mut w) = stream.into_split();
    write_frame(
        &mut w,
        &ClientMsg::Hello(Hello {
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: PROTOCOL_VERSION,
        }),
    )
    .await?;
    match read_frame::<_, ServerMsg>(&mut r).await? {
        ServerMsg::Hello(_) => {}
        other => anyhow::bail!("daemon handshake: {other:?}"),
    }
    write_frame(
        &mut w,
        &ClientMsg::SplitPaneIn {
            session,
            from,
            dir: SplitDir::Horizontal,
            cmd,
            env: vec![],
        },
    )
    .await?;
    match read_frame::<_, ServerMsg>(&mut r).await? {
        ServerMsg::Ack => Ok(viewer),
        ServerMsg::Error(e) => anyhow::bail!("{e}"),
        other => anyhow::bail!("unexpected reply: {other:?}"),
    }
}

/// Same resolution as the GUI client.
fn daemon_socket_path() -> std::path::PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        std::path::PathBuf::from(xdg).join("ply/sock")
    } else if let Some(home) = std::env::var_os("HOME") {
        std::path::PathBuf::from(home).join(".ply/run/sock")
    } else {
        std::path::PathBuf::from("/tmp").join(format!(
            "ply-{}/sock",
            std::env::var("USER").unwrap_or_else(|_| "anon".into())
        ))
    }
}

/// The messages one turn sends: `history` with the terminal context
/// attached to the outgoing copy of the last user message only, so the
/// history on disk stays the user's own words. With `redact` (a provider
/// off this machine) the question, the earlier user and assistant turns
/// and the context each go through `redact::redact` — at send time, so a
/// later switch to a local model still has the original text. Returns
/// how many secrets were blanked.
fn outgoing(history: &[Message], context: Option<&str>, redact: bool) -> (Vec<Message>, usize) {
    let mut count = 0usize;
    let mut scrub = |s: &str| {
        if !redact {
            return s.to_string();
        }
        let (r, n) = crate::redact::redact(s);
        count += n;
        r
    };
    // System prompts are ply's own text and the keymap reference, not
    // anything the user typed or a pane printed.
    let mut v: Vec<Message> = history
        .iter()
        .map(|m| Message {
            role: m.role.clone(),
            content: if m.role == "system" {
                m.content.clone()
            } else {
                scrub(&m.content)
            },
        })
        .collect();
    if let Some(ctx) = context
        && let Some(last) = v.iter_mut().rev().find(|m| m.role == "user")
    {
        // Redacted on its own, not after joining: a key block cut off at
        // the end of the question would otherwise swallow the context.
        last.content = format!(
            "{}\n\n[terminal context — the pane this chat was opened from]\n{}",
            last.content,
            scrub(ctx)
        );
    }
    (v, count)
}

/// `[2 secrets redacted before sending to anthropic]`, dim, so the user
/// knows why the model can't see something they can.
fn print_redacted(n: usize, provider_name: &str) -> Result<()> {
    if n == 0 {
        return Ok(());
    }
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "{dim}[{n} secret{s} redacted before sending to {provider_name}]{reset}",
        s = if n == 1 { "" } else { "s" },
        dim = ansi::DIM,
        reset = ansi::RESET,
    )?;
    out.flush()?;
    Ok(())
}

async fn run_turn(
    client: &reqwest::Client,
    provider: &Provider,
    provider_name: &str,
    history: &mut Vec<Message>,
    persist: &Persist,
    terminal_context: Option<String>,
) -> Result<()> {
    let (to_send, redacted) = outgoing(history, terminal_context.as_deref(), !provider.is_local());
    print_redacted(redacted, provider_name)?;
    // Print the header for the assistant's turn, then stream tokens
    // straight into stdout via a capturing sink so we can append the
    // full text back to history at the end + write it to disk.
    {
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "{bold}{orange}{label}{reset}",
            bold = ansi::BOLD,
            orange = ansi::ORANGE,
            reset = ansi::RESET,
            label = provider.label(),
        )?;
        out.flush()?;
    }
    let mut sink = CapturingSink::default();
    provider.stream(client, &to_send, &mut sink).await?;
    let assistant = Message::assistant(sink.captured);
    persist.append(&assistant);
    history.push(assistant);
    Ok(())
}

/// Forwards tokens to stdout (so the user sees them live) AND captures
/// them into a buffer so the REPL can append the full assistant turn
/// to the conversation history.
#[derive(Default)]
struct CapturingSink {
    captured: String,
    stdout: StdoutSinkLite,
}

impl TokenSink for CapturingSink {
    fn token(&mut self, s: &str) -> Result<()> {
        self.captured.push_str(s);
        self.stdout.token(s)
    }
    fn done(&mut self) -> Result<()> {
        self.stdout.done()
    }
}

/// Minimal stdout-flushing sink with no banner state — used as the
/// inner sink for `CapturingSink`.
#[derive(Default)]
struct StdoutSinkLite;

impl TokenSink for StdoutSinkLite {
    fn token(&mut self, s: &str) -> Result<()> {
        let mut h = std::io::stdout().lock();
        h.write_all(s.as_bytes())?;
        h.flush()?;
        Ok(())
    }
    fn done(&mut self) -> Result<()> {
        let mut h = std::io::stdout().lock();
        writeln!(h)?;
        writeln!(h)?;
        h.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_diff_block_prefers_diff_fences() {
        let text = "Here:\n```sh\nls\n```\nand\n```diff\n--- a\n+++ b\n@@ -1 +1 @@\n-x\n+y\n```\nthen\n```sh\necho\n```\n";
        let d = last_diff_block(text).unwrap();
        assert!(d.starts_with("--- a"));
        assert_eq!(last_diff_block("```sh\nls\n```\n").as_deref(), Some("ls\n"));
        assert!(last_diff_block("no fences").is_none());
    }

    #[test]
    fn last_code_block_picks_the_final_fence() {
        let text = "Try:\n```sh\nls -la\n```\nor\n```bash\ncargo test\n```\n";
        assert_eq!(last_code_block(text).as_deref(), Some("cargo test\n"));
        assert!(last_code_block("no code here").is_none());
    }

    // Fake secrets, assembled so the source holds no whole token.
    fn fake_history() -> Vec<Message> {
        let gh = format!("ghp_{}", "x".repeat(36));
        vec![
            Message::system("you are ply-ai; key: cmd+i opens you"),
            Message::user(format!("why does GITHUB_TOKEN={gh} fail?")),
            Message::assistant("Check that PGPASSWORD=hunter2 isn't also set."),
            Message::user("and now? password: hunter2"),
        ]
    }

    #[test]
    fn outgoing_redacts_question_history_and_context_for_remote() {
        let history = fake_history();
        let before = format!("{history:?}");
        let ctx = format!(
            "$ env\nAWS_ID={}{}\nHOME=/Users/me",
            "AKIA", "ABCDEFGHIJKLMNOP"
        );
        let (sent, n) = outgoing(&history, Some(&ctx), true);
        assert_eq!(n, 4);
        assert_eq!(sent[0].content, history[0].content, "system prompt as is");
        assert_eq!(sent[1].content, "why does GITHUB_TOKEN=[redacted] fail?");
        assert_eq!(
            sent[2].content,
            "Check that PGPASSWORD=[redacted] isn't also set."
        );
        assert_eq!(
            sent[3].content,
            "and now? password: [redacted]\n\n\
             [terminal context — the pane this chat was opened from]\n\
             $ env\nAWS_ID=[redacted]\nHOME=/Users/me"
        );
        // The history (what's on disk) keeps what the user typed.
        assert_eq!(format!("{history:?}"), before);
    }

    #[test]
    fn outgoing_leaves_local_requests_alone() {
        let history = fake_history();
        let ctx = format!("AWS_ID={}{}", "AKIA", "ABCDEFGHIJKLMNOP");
        let (sent, n) = outgoing(&history, Some(&ctx), false);
        assert_eq!(n, 0);
        assert_eq!(sent[1].content, history[1].content);
        assert!(sent[3].content.ends_with(&ctx));
    }

    #[test]
    fn only_loopback_providers_are_local() {
        let ollama = Provider::Ollama {
            url: "http://localhost:11434".into(),
            model: String::new(),
        };
        let lan = Provider::Ollama {
            url: "http://192.168.1.20:11434".into(),
            model: String::new(),
        };
        let anthropic = Provider::Anthropic {
            url: "https://api.anthropic.com".into(),
            api_key: String::new(),
            model: String::new(),
            max_tokens: 1,
        };
        let gateway = Provider::Openai {
            url: "http://127.0.0.1:4000/v1".into(),
            api_key: String::new(),
            model: String::new(),
        };
        assert!(ollama.is_local());
        assert!(gateway.is_local());
        assert!(!lan.is_local());
        assert!(!anthropic.is_local());
    }

    #[test]
    fn strip_ansi_removes_csi() {
        assert_eq!(strip_ansi("\x1b[31mhello\x1b[0m world"), "hello world");
        assert_eq!(strip_ansi("plain"), "plain");
        assert_eq!(strip_ansi("\x1b[38;2;1;2;3mx"), "x");
    }
}
