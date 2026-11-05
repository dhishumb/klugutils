//! Phase-1 ACP transport. Spawns the configured agent binary, speaks
//! JSON-RPC 2.0 over stdio as newline-delimited JSON - the ACP stdio
//! transport: one compact JSON value per line, `\n`-terminated, with no
//! embedded newline (not LSP's `Content-Length` framing) - and routes
//! streamed `session/update` notifications back as `AgentEvent`s.
//!
//! This is intentionally generic. Per-agent quirks (different update
//! shapes, custom capability negotiation) live in shims layered over this
//! transport — see `docs/AGENTS.md`.

use std::process::Stdio;
use std::sync::mpsc;

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Command;
use kludge_tab_api::SessionCtx;
use tokio::runtime::Handle;
use tokio::sync::mpsc as tmpsc;

use kludge_config::AgentConfig;

use super::{AgentEvent, AgentFactory, Session, Usage, UserMsg, estimate_tokens, render_context_block};

pub struct AcpFactory;
impl AgentFactory for AcpFactory {
    fn kind(&self) -> &str {
        "acp"
    }
    fn spawn(&self, cfg: &AgentConfig, rt: &Handle, ctx: &SessionCtx) -> Result<Session, String> {
        spawn(cfg, rt, ctx)
    }
}

pub fn spawn(cfg: &AgentConfig, rt: &Handle, ctx: &SessionCtx) -> Result<Session, String> {
    if cfg.command.is_empty() {
        return Err(format!("agent '{}': empty command", cfg.name));
    }

    let (event_tx, event_rx) = mpsc::channel::<AgentEvent>();
    let (user_tx, user_rx) = tmpsc::unbounded_channel::<UserMsg>();
    let name = cfg.name.clone();
    let command = cfg.command.clone();
    let env = cfg.env.clone();
    // The ACP `session/new` handshake reports a working directory to
    // the agent; it must be the session's, not the process's.
    let cwd = ctx.cwd().to_string_lossy().into_owned();

    rt.spawn(async move {
        if let Err(e) =
            run_acp_loop(name.clone(), command, env, cwd, user_rx, event_tx.clone()).await
        {
            let _ = event_tx.send(AgentEvent::Error(format!("{name}: {e}")));
        }
    });

    Ok(Session {
        agent_name: cfg.name.clone(),
        user_tx,
        event_rx,
    })
}

/// The transcript line for a spawned agent: the program only, never its
/// arguments (a configured `command` may carry a key or a token; the
/// transcript is shared by every attached terminal).
fn spawn_line(agent_name: &str, command: &[String]) -> String {
    let program = command.first().map(String::as_str).unwrap_or("");
    let more = if command.len() > 1 {
        format!(" + {} arg(s)", command.len() - 1)
    } else {
        String::new()
    };
    format!("spawned ACP agent '{agent_name}' ({program}{more})")
}

/// The transcript line for one line of the agent's stderr: as it is,
/// unless it holds a secret shape (`kludge_storage::mask_text` would
/// change it) - then a note in its place, never a masked copy.
fn stderr_line(agent_name: &str, line: &str) -> String {
    if kludge_storage::mask_text(line).1 {
        format!("{agent_name} > (agent stderr line withheld: looked like a secret)")
    } else {
        format!("{agent_name} > {line}")
    }
}

async fn run_acp_loop(
    agent_name: String,
    command: Vec<String>,
    env: std::collections::BTreeMap<String, String>,
    cwd: String,
    mut user_rx: tmpsc::UnboundedReceiver<UserMsg>,
    event_tx: mpsc::Sender<AgentEvent>,
) -> Result<(), String> {
    let mut cmd = Command::new(&command[0]);
    if command.len() > 1 {
        cmd.args(&command[1..]);
    }
    for (k, v) in &env {
        cmd.env(k, v);
    }
    // Run the agent child in the session's directory too, so relative
    // paths it resolves agree with the cwd reported in `session/new`.
    // In standalone mode this is the process cwd it would have
    // inherited anyway.
    cmd.current_dir(&cwd);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn().map_err(|e| format!("spawn '{}': {e}", command[0]))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "no stdin on agent child".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "no stdout on agent child".to_string())?;
    let stderr = child.stderr.take();

    let _ = event_tx.send(AgentEvent::System(spawn_line(&agent_name, &command)));

    // Forward stderr to system messages so the user can see startup errors.
    if let Some(stderr) = stderr {
        let event_tx = event_tx.clone();
        let agent_name = agent_name.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                let _ = event_tx.send(AgentEvent::System(stderr_line(&agent_name, &line)));
            }
        });
    }

    // Channels between the read-loop, write-loop, and the prompt loop.
    let (resp_tx, mut resp_rx) = tmpsc::unbounded_channel::<Value>();
    let event_tx_for_reads = event_tx.clone();
    tokio::spawn(read_loop(stdout, resp_tx, event_tx_for_reads));

    let mut writer = Writer::new(stdin);
    let mut next_id: u64 = 1;

    // initialize
    let init_id = next_id;
    next_id += 1;
    writer
        .send(&json_rpc_request(
            init_id,
            "initialize",
            serde_json::json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
            }),
        ))
        .await?;
    wait_for_result(&mut resp_rx, init_id).await?;

    // session/new
    let new_id = next_id;
    next_id += 1;
    writer
        .send(&json_rpc_request(
            new_id,
            "session/new",
            serde_json::json!({
                "cwd": cwd,
                "mcpServers": [],
            }),
        ))
        .await?;
    let new_resp = wait_for_result(&mut resp_rx, new_id).await?;
    let session_id = new_resp
        .get("sessionId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "session/new: missing sessionId".to_string())?
        .to_string();
    let _ = event_tx.send(AgentEvent::System(format!(
        "{agent_name} session ready ({session_id})"
    )));

    // user-msg pump
    while let Some(msg) = user_rx.recv().await {
        match msg {
            UserMsg::Reset => {
                let _ = event_tx.send(AgentEvent::System(format!(
                    "{agent_name}: reset (kludge will respawn the session next prompt)"
                )));
                break;
            }
            UserMsg::Cancel => {
                let req = serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "session/cancel",
                    "params": { "sessionId": session_id },
                });
                let _ = writer.send(&req).await;
                let _ = event_tx.send(AgentEvent::System(format!(
                    "{agent_name}: session/cancel sent"
                )));
            }
            UserMsg::Prompt {
                text,
                ctx,
                attachments,
                system_prompt,
            } => {
                let prefix = render_context_block(&ctx, &attachments);
                let mut full = String::new();
                if let Some(sp) = system_prompt.as_deref() {
                    full.push_str("[system] ");
                    full.push_str(sp);
                    full.push_str("\n---\n");
                }
                if !prefix.is_empty() {
                    full.push_str(&prefix);
                    full.push_str("\n---\n");
                }
                full.push_str(&text);
                let input_tokens = estimate_tokens(&full);

                let id = next_id;
                next_id += 1;
                let req = json_rpc_request(
                    id,
                    "session/prompt",
                    serde_json::json!({
                        "sessionId": session_id,
                        "prompt": [{ "type": "text", "text": full }],
                    }),
                );
                if let Err(e) = writer.send(&req).await {
                    let _ = event_tx.send(AgentEvent::Error(format!("write: {e}")));
                    break;
                }
                let usage = match wait_for_result(&mut resp_rx, id).await {
                    Ok(result) => result
                        .get("usage")
                        .and_then(parse_usage_value)
                        .or(Some(Usage {
                            input_tokens,
                            output_tokens: 0,
                        })),
                    Err(e) => {
                        let _ = event_tx.send(AgentEvent::Error(e));
                        Some(Usage {
                            input_tokens,
                            output_tokens: 0,
                        })
                    }
                };
                let _ = event_tx.send(AgentEvent::Done { usage });
            }
        }
    }

    let _ = child.kill().await;
    Ok(())
}

/// The agent's stdin: one compact JSON value per line.
struct Writer<W> {
    out: W,
}

impl<W: AsyncWrite + Unpin> Writer<W> {
    fn new(out: W) -> Self {
        Self { out }
    }

    /// One JSON-RPC message as `<compact json>\n`, no header. `to_vec`
    /// never pretty-prints and escapes a newline inside a string, so the
    /// line has no embedded newline.
    async fn send(&mut self, value: &Value) -> Result<(), String> {
        let mut line = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        line.push(b'\n');
        self.out.write_all(&line).await.map_err(|e| e.to_string())?;
        self.out.flush().await.map_err(|e| e.to_string())?;
        Ok(())
    }
}

async fn read_loop<R: AsyncRead + Unpin>(
    stdout: R,
    resp_tx: tmpsc::UnboundedSender<Value>,
    event_tx: mpsc::Sender<AgentEvent>,
) {
    let mut reader = BufReader::new(stdout);
    loop {
        match read_message(&mut reader).await {
            Ok(Some(value)) => {
                handle_message(value, &resp_tx, &event_tx);
            }
            Ok(None) => break,
            Err(e) => {
                let _ = event_tx.send(AgentEvent::Error(format!("read: {e}")));
                break;
            }
        }
    }
}

/// The next JSON-RPC message: one line, one JSON value (`\n` or `\r\n`
/// ended). Blank lines and lines that are not JSON - a stray print on
/// the agent's stdout at startup, invalid UTF-8 included - are skipped;
/// EOF is `None`. Bytes, not `read_line`: a non-UTF-8 line would be an
/// error there and end the read loop.
async fn read_message<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Option<Value>, String> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(trimmed) {
            return Ok(Some(value));
        }
    }
}

fn handle_message(
    value: Value,
    resp_tx: &tmpsc::UnboundedSender<Value>,
    event_tx: &mpsc::Sender<AgentEvent>,
) {
    if value.get("id").is_some() && (value.get("result").is_some() || value.get("error").is_some())
    {
        let _ = resp_tx.send(value);
        return;
    }
    let Some(method) = value.get("method").and_then(|v| v.as_str()) else {
        return;
    };
    match method {
        "session/update" => {
            if let Some(text) = update_to_text(&value) {
                let _ = event_tx.send(AgentEvent::Token(text));
            }
        }
        other => {
            let _ = event_tx.send(AgentEvent::System(format!("unhandled: {other}")));
        }
    }
}

fn update_to_text(notif: &Value) -> Option<String> {
    let update = notif.pointer("/params/update")?;
    let kind = update.get("sessionUpdate").and_then(|v| v.as_str())?;
    match kind {
        "agent_message_chunk" | "user_message_chunk" => {
            let content = update.get("content")?;
            content
                .get("text")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        }
        "tool_call" | "tool_call_update" => {
            let title = update
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("tool");
            Some(format!("\n[{kind}: {title}]\n"))
        }
        _ => None,
    }
}

async fn wait_for_result(rx: &mut tmpsc::UnboundedReceiver<Value>, id: u64) -> Result<Value, String> {
    while let Some(value) = rx.recv().await {
        let matches = value.get("id").and_then(|v| v.as_u64()) == Some(id);
        if !matches {
            continue;
        }
        if let Some(err) = value.get("error") {
            return Err(format!("{err}"));
        }
        return Ok(value
            .get("result")
            .cloned()
            .unwrap_or_else(|| Value::Object(Default::default())));
    }
    Err("agent stream ended before reply".into())
}

fn parse_usage_value(v: &Value) -> Option<Usage> {
    let obj = v.as_object()?;
    let take = |keys: &[&str]| -> u32 {
        for k in keys {
            if let Some(n) = obj.get(*k).and_then(|x| x.as_u64()) {
                return n.min(u32::MAX as u64) as u32;
            }
        }
        0
    };
    let input = take(&[
        "input_tokens",
        "inputTokens",
        "prompt_tokens",
        "promptTokens",
    ]);
    let output = take(&[
        "output_tokens",
        "outputTokens",
        "completion_tokens",
        "completionTokens",
    ]);
    if input == 0 && output == 0 {
        return None;
    }
    Some(Usage {
        input_tokens: input,
        output_tokens: output,
    })
}

fn json_rpc_request(id: u64, method: &str, params: Value) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared transcript names the program, never its arguments, and
    /// withholds a stderr line that looks like a secret.
    #[test]
    fn the_spawn_and_stderr_lines_keep_secrets_out() {
        let cmd = vec!["my-agent".to_string(), "--api-key".into(), "sk-fake-1".into()];
        let line = spawn_line("claude", &cmd);
        assert_eq!(line, "spawned ACP agent 'claude' (my-agent + 2 arg(s))");
        assert_eq!(
            spawn_line("c", &["claude-code-acp".into()]),
            "spawned ACP agent 'c' (claude-code-acp)"
        );
        assert_eq!(stderr_line("c", "starting up"), "c > starting up");
        let s = stderr_line("c", "using token=tok-fake-2");
        assert!(!s.contains("tok-fake-2") && s.contains("withheld"), "{s}");
    }

    async fn written(value: &Value) -> Vec<u8> {
        let mut writer = Writer::new(Vec::<u8>::new());
        writer.send(value).await.expect("send");
        writer.out
    }

    #[tokio::test]
    async fn send_writes_one_compact_line_with_no_header() {
        let req = json_rpc_request(1, "initialize", serde_json::json!({ "protocolVersion": 1 }));
        let bytes = written(&req).await;
        let mut expected = serde_json::to_vec(&req).unwrap();
        expected.push(b'\n');
        assert_eq!(bytes, expected);
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("Content-Length"), "{text}");
        assert_eq!(text.matches('\n').count(), 1, "{text}");
        assert!(text.ends_with('\n'));
    }

    #[tokio::test]
    async fn a_newline_inside_a_string_stays_on_one_line() {
        let req = json_rpc_request(
            3,
            "session/prompt",
            serde_json::json!({ "prompt": [{ "type": "text", "text": "line one\nline two\r\n" }] }),
        );
        let text = String::from_utf8(written(&req).await).unwrap();
        assert_eq!(text.matches('\n').count(), 1, "{text}");
        assert!(text.contains("line one\\nline two\\r\\n"), "{text}");
    }

    #[tokio::test]
    async fn read_message_takes_one_value_per_line() {
        let input: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\r\n\n   \r\n{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"sessionId\":\"s\"}}\n";
        let mut reader = BufReader::new(input);
        let first = read_message(&mut reader).await.unwrap().expect("first");
        assert_eq!(first["id"], 1);
        let second = read_message(&mut reader).await.unwrap().expect("second");
        assert_eq!(second["id"], 2);
        assert_eq!(second["result"]["sessionId"], "s");
        assert_eq!(read_message(&mut reader).await.unwrap(), None);
    }

    #[tokio::test]
    async fn read_message_skips_a_line_that_is_not_json() {
        let input: &[u8] = b"Copilot starting up...\n{not json either\n\xff\xfe binary noise\n{\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{}}\n";
        let mut reader = BufReader::new(input);
        let msg = read_message(&mut reader).await.unwrap().expect("message");
        assert_eq!(msg["id"], 7);
        assert_eq!(read_message(&mut reader).await.unwrap(), None);
    }

    #[tokio::test]
    async fn read_message_at_eof_is_none() {
        let mut reader = BufReader::new(&b""[..]);
        assert_eq!(read_message(&mut reader).await.unwrap(), None);
        // A last line without its newline still counts as a message.
        let mut reader = BufReader::new(&b"{\"id\":1,\"result\":{}}"[..]);
        assert_eq!(read_message(&mut reader).await.unwrap().unwrap()["id"], 1);
        assert_eq!(read_message(&mut reader).await.unwrap(), None);
    }

    #[tokio::test]
    async fn writer_and_reader_round_trip() {
        let (client, agent) = tokio::io::duplex(4096);
        let mut writer = Writer::new(client);
        let req = json_rpc_request(
            5,
            "session/new",
            serde_json::json!({ "cwd": "/tmp/x y", "mcpServers": [], "note": "a\nb" }),
        );
        writer.send(&req).await.unwrap();
        let cancel = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": { "sessionId": "s" },
        });
        writer.send(&cancel).await.unwrap();
        drop(writer);
        let mut reader = BufReader::new(agent);
        assert_eq!(read_message(&mut reader).await.unwrap(), Some(req));
        assert_eq!(read_message(&mut reader).await.unwrap(), Some(cancel));
        assert_eq!(read_message(&mut reader).await.unwrap(), None);
    }

    #[tokio::test]
    async fn read_loop_routes_responses_and_session_updates() {
        let input: &[u8] = b"banner line\n{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":1}}\n{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"s\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"hello\"}}}}\r\n{\"jsonrpc\":\"2.0\",\"id\":2,\"error\":{\"code\":-1,\"message\":\"no\"}}\n";
        let (resp_tx, mut resp_rx) = tmpsc::unbounded_channel::<Value>();
        let (event_tx, event_rx) = mpsc::channel::<AgentEvent>();
        read_loop(input, resp_tx, event_tx).await;

        let init = wait_for_result(&mut resp_rx, 1).await.unwrap();
        assert_eq!(init["protocolVersion"], 1);
        assert!(wait_for_result(&mut resp_rx, 2).await.is_err());
        let events: Vec<AgentEvent> = event_rx.try_iter().collect();
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], AgentEvent::Token(t) if t == "hello"));
    }
}
