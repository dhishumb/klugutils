//! An ACP (Agent Client Protocol) client: issei is the *client*, the
//! coding agent (`claude-code-acp`, `gemini --acp`, `codex-acp`, …) is a
//! child process speaking JSON-RPC 2.0, one message per line, on its
//! stdio. The shape is copied from kludge's agent pump and corrected
//! against the protocol schema: newline framing (not `Content-Length`),
//! the agent's own requests are answered (permission prompts, file
//! reads and writes), and a cancel goes out while a turn is running.
//!
//! One task owns the child; the UI talks to it through [`AgentHandle`]
//! and hears back through [`AgentEvent`]s.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
};

/// How to start the agent.
#[derive(Clone, Debug)]
pub struct AgentSpec {
    pub command: Vec<String>,
    /// `KEY=value` pairs added to the agent's environment.
    pub env: Vec<String>,
    pub cwd: PathBuf,
    /// Answer every permission request with the first "allow" option.
    pub auto_approve: bool,
}

/// A diff an edit tool reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffSummary {
    pub path: String,
    pub old_text: Option<String>,
    pub new_text: String,
}

/// One entry of the agent's plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanEntry {
    pub content: String,
    pub status: String,
    pub priority: String,
}

/// A choice the agent offers for a permission request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermOption {
    pub id: String,
    pub name: String,
    /// `allow_once` | `allow_always` | `reject_once` | `reject_always`.
    pub kind: String,
}

/// What the agent did, in order.
#[derive(Clone, Debug)]
pub enum AgentEvent {
    /// Handshake done; `agent` is the name it reported.
    Started {
        agent: String,
    },
    Text(String),
    Thought(String),
    ToolCall {
        id: String,
        title: String,
        kind: String,
        status: String,
        locations: Vec<String>,
    },
    ToolUpdate {
        id: String,
        title: Option<String>,
        kind: Option<String>,
        status: Option<String>,
        locations: Vec<String>,
        diffs: Vec<DiffSummary>,
        /// Text content the tool produced (command output, search hits).
        output: Option<String>,
    },
    Plan(Vec<PlanEntry>),
    /// The agent asks before a tool runs; answer with
    /// [`AgentCmd::Answer`] (the `request` id as given here).
    Permission {
        request: Value,
        title: String,
        diffs: Vec<DiffSummary>,
        options: Vec<PermOption>,
    },
    /// The agent wrote `path` through issei (`fs/write_text_file`).
    FileWritten(PathBuf),
    /// The prompt returned: `end_turn`, `cancelled`, `max_tokens`, …
    TurnDone {
        stop_reason: String,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
    },
    Stderr(String),
    Error(String),
    /// The child is gone (after `Stop`, or by itself).
    Exited,
}

/// What the UI sends the agent task.
#[derive(Debug)]
pub enum AgentCmd {
    Prompt(String),
    Cancel,
    Answer {
        request: Value,
        option_id: String,
    },
    Stop,
    /// The age rule's sweep ([`crate::sweep`]): release what the agent
    /// task keeps for convenience if it went unused for a day (the local
    /// model's conversation; an ACP agent keeps its own, nothing here).
    Sweep,
}

/// The UI's side of a running agent.
#[derive(Clone, Debug)]
pub struct AgentHandle {
    tx: mpsc::UnboundedSender<AgentCmd>,
}

impl AgentHandle {
    pub(crate) fn new(tx: mpsc::UnboundedSender<AgentCmd>) -> Self {
        Self { tx }
    }

    pub fn prompt(&self, text: impl Into<String>) {
        let _ = self.tx.send(AgentCmd::Prompt(text.into()));
    }

    pub fn cancel(&self) {
        let _ = self.tx.send(AgentCmd::Cancel);
    }

    pub fn answer(&self, request: Value, option_id: impl Into<String>) {
        let _ = self.tx.send(AgentCmd::Answer {
            request,
            option_id: option_id.into(),
        });
    }

    pub fn stop(&self) {
        let _ = self.tx.send(AgentCmd::Stop);
    }

    pub fn sweep(&self) {
        let _ = self.tx.send(AgentCmd::Sweep);
    }
}

/// Start the agent on the current tokio runtime. Events arrive on
/// `events` until `Exited`.
pub fn spawn(spec: AgentSpec, events: mpsc::UnboundedSender<AgentEvent>) -> AgentHandle {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        if let Err(e) = run(spec, events.clone(), rx).await {
            let _ = events.send(AgentEvent::Error(e.to_string()));
        }
        let _ = events.send(AgentEvent::Exited);
    });
    AgentHandle { tx }
}

struct Client {
    out: mpsc::UnboundedSender<String>,
    next_id: u64,
    pending: HashMap<u64, oneshot::Sender<Result<Value, String>>>,
    events: mpsc::UnboundedSender<AgentEvent>,
    session_id: Option<String>,
    auto_approve: bool,
    /// Permission requests shown to the user and not yet answered.
    open_permissions: Vec<Value>,
}

impl Client {
    fn request(&mut self, method: &str, params: Value) -> oneshot::Receiver<Result<Value, String>> {
        let id = self.next_id;
        self.next_id += 1;
        let (tx, rx) = oneshot::channel();
        self.pending.insert(id, tx);
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        rx
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn respond(&self, id: &Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    fn respond_error(&self, id: &Value, code: i64, message: impl Into<String>) {
        self.send(
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message.into()}}),
        );
    }

    fn send(&self, v: Value) {
        let _ = self.out.send(v.to_string());
    }

    fn emit(&self, ev: AgentEvent) {
        let _ = self.events.send(ev);
    }

    /// One line from the agent.
    fn on_line(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                // Agents sometimes log to stdout before speaking JSON.
                self.emit(AgentEvent::Stderr(line.to_string()));
                return;
            }
        };
        match (v.get("id"), v.get("method")) {
            (Some(id), Some(method)) => {
                let id = id.clone();
                let method = method.as_str().unwrap_or("").to_string();
                self.on_request(
                    &id,
                    &method,
                    v.get("params").cloned().unwrap_or(Value::Null),
                );
            }
            (None, Some(method)) => {
                if method == "session/update" {
                    self.on_update(v.get("params").unwrap_or(&Value::Null));
                }
            }
            (Some(id), None) => {
                let Some(id) = id.as_u64() else {
                    return;
                };
                if let Some(tx) = self.pending.remove(&id) {
                    let r = match v.get("error") {
                        Some(e) => Err(format!(
                            "{} (code {})",
                            e["message"].as_str().unwrap_or("agent error"),
                            e["code"]
                        )),
                        None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    let _ = tx.send(r);
                }
            }
            (None, None) => {}
        }
    }

    fn on_request(&mut self, id: &Value, method: &str, params: Value) {
        match method {
            "session/request_permission" => {
                let options: Vec<PermOption> = params["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|o| PermOption {
                        id: o["optionId"].as_str().unwrap_or("").to_string(),
                        name: o["name"].as_str().unwrap_or("").to_string(),
                        kind: o["kind"].as_str().unwrap_or("").to_string(),
                    })
                    .collect();
                if self.auto_approve {
                    let pick = options
                        .iter()
                        .find(|o| o.kind == "allow_once")
                        .or_else(|| options.iter().find(|o| o.kind == "allow_always"))
                        .or_else(|| options.first());
                    match pick {
                        Some(o) => {
                            let oid = o.id.clone();
                            self.respond(
                                id,
                                json!({"outcome": {"outcome": "selected", "optionId": oid}}),
                            );
                        }
                        None => self.respond(id, json!({"outcome": {"outcome": "cancelled"}})),
                    }
                    return;
                }
                let tc = &params["toolCall"];
                let title = tc["title"].as_str().unwrap_or("tool call").to_string();
                let diffs = diffs_of(&tc["content"]);
                self.open_permissions.push(id.clone());
                self.emit(AgentEvent::Permission {
                    request: id.clone(),
                    title,
                    diffs,
                    options,
                });
            }
            "fs/read_text_file" => {
                let path = PathBuf::from(params["path"].as_str().unwrap_or(""));
                match std::fs::read_to_string(&path) {
                    Ok(text) => {
                        let line = params["line"].as_u64().unwrap_or(1).max(1) as usize;
                        let limit = params["limit"].as_u64().map(|l| l as usize);
                        let content: String = match (line > 1, limit) {
                            (false, None) => text,
                            _ => {
                                let it = text.lines().skip(line - 1);
                                let lines: Vec<&str> = match limit {
                                    Some(n) => it.take(n).collect(),
                                    None => it.collect(),
                                };
                                let mut s = lines.join("\n");
                                if !lines.is_empty() {
                                    s.push('\n');
                                }
                                s
                            }
                        };
                        self.respond(id, json!({"content": content}));
                    }
                    Err(e) => self.respond_error(id, -32603, format!("{}: {e}", path.display())),
                }
            }
            "fs/write_text_file" => {
                let path = PathBuf::from(params["path"].as_str().unwrap_or(""));
                let content = params["content"].as_str().unwrap_or("");
                let r = path
                    .parent()
                    .map(std::fs::create_dir_all)
                    .unwrap_or(Ok(()))
                    .and_then(|()| std::fs::write(&path, content));
                match r {
                    Ok(()) => {
                        self.respond(id, json!({}));
                        self.emit(AgentEvent::FileWritten(path));
                    }
                    Err(e) => self.respond_error(id, -32603, format!("{}: {e}", path.display())),
                }
            }
            _ => self.respond_error(id, -32601, format!("issei does not implement {method}")),
        }
    }

    fn on_update(&mut self, params: &Value) {
        let u = &params["update"];
        let text_of = |v: &Value| v["content"]["text"].as_str().map(str::to_string);
        match u["sessionUpdate"].as_str().unwrap_or("") {
            "agent_message_chunk" => {
                if let Some(t) = text_of(u) {
                    self.emit(AgentEvent::Text(t));
                }
            }
            "agent_thought_chunk" => {
                if let Some(t) = text_of(u) {
                    self.emit(AgentEvent::Thought(t));
                }
            }
            "tool_call" => self.emit(AgentEvent::ToolCall {
                id: u["toolCallId"].as_str().unwrap_or("").to_string(),
                title: u["title"].as_str().unwrap_or("").to_string(),
                kind: u["kind"].as_str().unwrap_or("other").to_string(),
                status: u["status"].as_str().unwrap_or("pending").to_string(),
                locations: locations_of(&u["locations"]),
            }),
            "tool_call_update" => self.emit(AgentEvent::ToolUpdate {
                id: u["toolCallId"].as_str().unwrap_or("").to_string(),
                title: u["title"].as_str().map(str::to_string),
                kind: u["kind"].as_str().map(str::to_string),
                status: u["status"].as_str().map(str::to_string),
                locations: locations_of(&u["locations"]),
                diffs: diffs_of(&u["content"]),
                output: output_of(&u["content"]),
            }),
            "plan" => self.emit(AgentEvent::Plan(
                u["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| PlanEntry {
                        content: e["content"].as_str().unwrap_or("").to_string(),
                        status: e["status"].as_str().unwrap_or("pending").to_string(),
                        priority: e["priority"].as_str().unwrap_or("medium").to_string(),
                    })
                    .collect(),
            )),
            _ => {}
        }
    }

    /// Answer every open permission request "cancelled" (the protocol
    /// asks for that when the turn is cancelled).
    fn cancel_permissions(&mut self) {
        for id in std::mem::take(&mut self.open_permissions) {
            self.respond(&id, json!({"outcome": {"outcome": "cancelled"}}));
        }
    }
}

fn locations_of(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            let p = l["path"].as_str()?;
            Some(match l["line"].as_u64() {
                Some(n) => format!("{p}:{n}"),
                None => p.to_string(),
            })
        })
        .collect()
}

fn diffs_of(content: &Value) -> Vec<DiffSummary> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == "diff")
        .map(|c| DiffSummary {
            path: c["path"].as_str().unwrap_or("").to_string(),
            old_text: c["oldText"].as_str().map(str::to_string),
            new_text: c["newText"].as_str().unwrap_or("").to_string(),
        })
        .collect()
}

fn output_of(content: &Value) -> Option<String> {
    let parts: Vec<&str> = content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == "content")
        .filter_map(|c| c["content"]["text"].as_str())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// Wait for one response while still serving everything else the
/// agent sends.
async fn await_response(
    client: &mut Client,
    lines: &mut mpsc::UnboundedReceiver<String>,
    mut rx: oneshot::Receiver<Result<Value, String>>,
    what: &str,
) -> anyhow::Result<Value> {
    loop {
        tokio::select! {
            r = &mut rx => {
                return r.map_err(|_| anyhow::anyhow!("agent went away during {what}"))?
                    .map_err(|e| anyhow::anyhow!("{what}: {e}"));
            }
            line = lines.recv() => match line {
                Some(l) => client.on_line(&l),
                None => anyhow::bail!("agent closed its output during {what}"),
            }
        }
    }
}

pub(crate) async fn run(
    spec: AgentSpec,
    events: mpsc::UnboundedSender<AgentEvent>,
    mut cmds: mpsc::UnboundedReceiver<AgentCmd>,
) -> anyhow::Result<()> {
    let Some((program, args)) = spec.command.split_first() else {
        anyhow::bail!("no agent command set (Settings → work: agent command)");
    };
    if which::which(program).is_err() && !Path::new(program).is_file() {
        anyhow::bail!(
            "agent `{program}` is not on PATH; install it (`copilot --acp` needs the GitHub Copilot CLI) or change the agent command in Settings"
        );
    }
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(&spec.cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for kv in &spec.env {
        if let Some((k, v)) = kv.split_once('=') {
            cmd.env(k, v);
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow::anyhow!("start agent `{program}`: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");

    // Writer: lines in, newline-delimited JSON out.
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(line) = out_rx.recv().await {
            if stdin.write_all(line.as_bytes()).await.is_err()
                || stdin.write_all(b"\n").await.is_err()
                || stdin.flush().await.is_err()
            {
                break;
            }
        }
    });
    // Reader: one message per line.
    let (in_tx, mut in_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            if in_tx.send(l).is_err() {
                break;
            }
        }
    });
    {
        let events = events.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if !l.trim().is_empty() {
                    let _ = events.send(AgentEvent::Stderr(l));
                }
            }
        });
    }

    let mut client = Client {
        out: out_tx,
        next_id: 1,
        pending: HashMap::new(),
        events: events.clone(),
        session_id: None,
        auto_approve: spec.auto_approve,
        open_permissions: Vec::new(),
    };

    let init = client.request(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": {"readTextFile": true, "writeTextFile": true},
                "terminal": false
            },
            "clientInfo": {"name": "issei", "version": env!("CARGO_PKG_VERSION")}
        }),
    );
    let init = await_response(&mut client, &mut in_rx, init, "initialize").await?;
    let agent_name = init["agentInfo"]["name"]
        .as_str()
        .unwrap_or(program)
        .to_string();
    let new = client.request(
        "session/new",
        json!({"cwd": spec.cwd.display().to_string(), "mcpServers": []}),
    );
    let new = match await_response(&mut client, &mut in_rx, new, "session/new").await {
        Ok(v) => v,
        Err(e) if e.to_string().contains("-32000") || e.to_string().contains("auth") => {
            anyhow::bail!("{e}; the agent wants you to log in first (run it once outside issei)");
        }
        Err(e) => return Err(e),
    };
    let sid = new["sessionId"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("session/new returned no sessionId"))?
        .to_string();
    client.session_id = Some(sid.clone());
    client.emit(AgentEvent::Started { agent: agent_name });

    let mut turn: Option<oneshot::Receiver<Result<Value, String>>> = None;
    loop {
        tokio::select! {
            cmd = cmds.recv() => match cmd {
                None | Some(AgentCmd::Stop) => break,
                Some(AgentCmd::Prompt(text)) => {
                    if turn.is_some() {
                        client.emit(AgentEvent::Error("the agent is still working; cancel first".into()));
                        continue;
                    }
                    turn = Some(client.request(
                        "session/prompt",
                        json!({"sessionId": sid, "prompt": [{"type": "text", "text": text}]}),
                    ));
                }
                Some(AgentCmd::Cancel) => {
                    if turn.is_some() {
                        client.cancel_permissions();
                        client.notify("session/cancel", json!({"sessionId": sid}));
                    }
                }
                Some(AgentCmd::Answer { request, option_id }) => {
                    client.open_permissions.retain(|r| *r != request);
                    client.respond(
                        &request,
                        json!({"outcome": {"outcome": "selected", "optionId": option_id}}),
                    );
                }
                // The agent holds its own conversation; issei keeps none.
                Some(AgentCmd::Sweep) => {}
            },
            line = in_rx.recv() => match line {
                Some(l) => client.on_line(&l),
                None => {
                    if turn.is_some() {
                        client.emit(AgentEvent::Error("the agent exited mid-turn".into()));
                    }
                    break;
                }
            },
            r = async { turn.as_mut().expect("guarded").await }, if turn.is_some() => {
                turn = None;
                match r {
                    Ok(Ok(v)) => client.emit(AgentEvent::TurnDone {
                        stop_reason: v["stopReason"].as_str().unwrap_or("end_turn").to_string(),
                        input_tokens: v["usage"]["inputTokens"].as_u64(),
                        output_tokens: v["usage"]["outputTokens"].as_u64(),
                    }),
                    Ok(Err(e)) => client.emit(AgentEvent::Error(format!("prompt failed: {e}"))),
                    Err(_) => client.emit(AgentEvent::Error("the agent went away mid-turn".into())),
                }
            }
        }
    }
    // Stop: ask nicely, then kill_on_drop does the rest.
    drop(client);
    let _ = tokio::time::timeout(std::time::Duration::from_millis(300), child.wait()).await;
    let _ = child.kill().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_parsing_covers_every_kind() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (out, _out_rx) = mpsc::unbounded_channel();
        let mut c = Client {
            out,
            next_id: 1,
            pending: HashMap::new(),
            events: tx,
            session_id: Some("s".into()),
            auto_approve: false,
            open_permissions: Vec::new(),
        };
        c.on_line(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}}}}"#);
        c.on_line(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Edit a.rs","kind":"edit","status":"pending","locations":[{"path":"/r/a.rs","line":3}]}}}"#);
        c.on_line(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","content":[{"type":"diff","path":"/r/a.rs","oldText":"a","newText":"b"},{"type":"content","content":{"type":"text","text":"ok"}}]}}}"#);
        c.on_line(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"plan","entries":[{"content":"read","priority":"high","status":"in_progress"}]}}}"#);
        c.on_line("not json at all");
        let mut got = Vec::new();
        while let Ok(e) = rx.try_recv() {
            got.push(e);
        }
        assert!(matches!(&got[0], AgentEvent::Text(t) if t == "hi"));
        assert!(
            matches!(&got[1], AgentEvent::ToolCall { id, kind, locations, .. }
            if id == "t1" && kind == "edit" && locations == &["/r/a.rs:3"])
        );
        assert!(
            matches!(&got[2], AgentEvent::ToolUpdate { status: Some(s), diffs, output: Some(o), .. }
            if s == "completed" && diffs[0].new_text == "b" && o == "ok")
        );
        assert!(matches!(&got[3], AgentEvent::Plan(p) if p[0].status == "in_progress"));
        assert!(matches!(&got[4], AgentEvent::Stderr(_)));
    }

    #[test]
    fn permission_is_auto_answered_or_surfaced() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (out, mut out_rx) = mpsc::unbounded_channel();
        let mut c = Client {
            out,
            next_id: 1,
            pending: HashMap::new(),
            events: tx,
            session_id: Some("s".into()),
            auto_approve: true,
            open_permissions: Vec::new(),
        };
        let req = r#"{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"sessionId":"s","toolCall":{"toolCallId":"t1","title":"Edit x"},"options":[{"optionId":"r","name":"Reject","kind":"reject_once"},{"optionId":"a","name":"Allow","kind":"allow_once"}]}}"#;
        c.on_line(req);
        let sent: Value = serde_json::from_str(&out_rx.try_recv().unwrap()).unwrap();
        assert_eq!(sent["id"], 7);
        assert_eq!(sent["result"]["outcome"]["optionId"], "a");
        assert!(rx.try_recv().is_err(), "nothing asked of the user");

        c.auto_approve = false;
        c.on_line(req);
        assert!(out_rx.try_recv().is_err(), "waits for the user");
        assert!(
            matches!(rx.try_recv().unwrap(), AgentEvent::Permission { options, .. } if options.len() == 2)
        );
        c.cancel_permissions();
        let sent: Value = serde_json::from_str(&out_rx.try_recv().unwrap()).unwrap();
        assert_eq!(sent["result"]["outcome"]["outcome"], "cancelled");

        c.on_line(r#"{"jsonrpc":"2.0","id":"x","method":"terminal/create","params":{}}"#);
        let sent: Value = serde_json::from_str(&out_rx.try_recv().unwrap()).unwrap();
        assert_eq!(sent["error"]["code"], -32601);
    }

    #[test]
    fn fs_requests_read_and_write() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("sub").join("a.txt");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (out, mut out_rx) = mpsc::unbounded_channel();
        let mut c = Client {
            out,
            next_id: 1,
            pending: HashMap::new(),
            events: tx,
            session_id: None,
            auto_approve: false,
            open_permissions: Vec::new(),
        };
        c.on_line(&json!({"jsonrpc":"2.0","id":1,"method":"fs/write_text_file","params":{"sessionId":"s","path":f,"content":"l1\nl2\nl3\n"}}).to_string());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "l1\nl2\nl3\n");
        assert!(matches!(rx.try_recv().unwrap(), AgentEvent::FileWritten(p) if p == f));
        let _ = out_rx.try_recv().unwrap();
        c.on_line(&json!({"jsonrpc":"2.0","id":2,"method":"fs/read_text_file","params":{"sessionId":"s","path":f,"line":2,"limit":1}}).to_string());
        let sent: Value = serde_json::from_str(&out_rx.try_recv().unwrap()).unwrap();
        assert_eq!(sent["result"]["content"], "l2\n");
        c.on_line(&json!({"jsonrpc":"2.0","id":3,"method":"fs/read_text_file","params":{"sessionId":"s","path":dir.path().join("missing")}}).to_string());
        let sent: Value = serde_json::from_str(&out_rx.try_recv().unwrap()).unwrap();
        assert!(
            sent["error"]["message"]
                .as_str()
                .unwrap()
                .contains("missing")
        );
    }
}
