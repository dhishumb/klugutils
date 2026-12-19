//! A coding agent on a local model server. aalpaca and Ollama speak the
//! same chat wire (`/api/chat` with `tools`, streamed as one JSON object
//! per line), so one client covers both: the servers are tried in the
//! configured order and the first one that answers is used. The model
//! calls tools; issei runs them in the story's repos (read, list,
//! search, write, run a command), asks before a write or a command
//! like an ACP agent would, and feeds the result back. The UI sees the
//! same [`AgentEvent`]s as from an ACP agent and talks through the same
//! [`AgentHandle`].

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::acp::{AgentCmd, AgentEvent, AgentHandle, DiffSummary, PermOption};

/// How to reach the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalSpec {
    /// `(name, base url)` in order of preference, e.g.
    /// `("aalpaca", "http://127.0.0.1:11435")`.
    pub servers: Vec<(String, String)>,
    /// A model tag; empty = the first of [`MODEL_PREFERENCE`] the server
    /// lists, else its first chat model.
    pub model: String,
    /// The repos the agent may touch; the first is its working
    /// directory and what relative paths mean.
    pub roots: Vec<PathBuf>,
    /// Run writes and commands without asking.
    pub auto_approve: bool,
}

/// Models worth coding with, best first; names are matched with `:`
/// read as `-` (Ollama says `qwen3:30b-a3b`, aalpaca `qwen3-30b-a3b`).
pub const MODEL_PREFERENCE: &[&str] = &[
    "qwen3-coder",
    "qwen3-30b-a3b",
    "qwen3-32b",
    "gemma4-31b",
    "gemma4",
    "qwen3",
    "llama3.1-8b",
    "llama3.1",
    "llama3",
];

/// Not chat models: never picked automatically.
const NOT_CHAT: &[&str] = &["embed", "whisper", "bge", "minilm", "rerank"];

/// The server and model a session runs on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
    pub server: String,
    pub url: String,
    pub model: String,
}

impl Picked {
    /// What the UI calls the agent.
    pub fn label(&self) -> String {
        format!("{} · {}", self.server, self.model)
    }
}

/// `name=url`, as the setting stores it. A bare URL is named by its
/// port.
pub fn parse_server(entry: &str) -> Option<(String, String)> {
    let e = entry.trim();
    if e.is_empty() {
        return None;
    }
    let (name, url) = match e.split_once('=') {
        Some((n, u)) if !n.trim().is_empty() => (n.trim().to_string(), u.trim()),
        _ => (e.rsplit(':').next().unwrap_or(e).to_string(), e),
    };
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return None;
    }
    Some((name, url.trim_end_matches('/').to_string()))
}

fn norm(name: &str) -> String {
    name.trim()
        .to_ascii_lowercase()
        .replace(':', "-")
        .trim_end_matches("-latest")
        .to_string()
}

/// The model to use among `listed`: `wanted` if the server has it,
/// else the first preferred one, else the first chat model.
pub fn pick_model(listed: &[String], wanted: &str) -> Option<String> {
    if !wanted.trim().is_empty() {
        let w = norm(wanted);
        return listed.iter().find(|m| norm(m) == w).cloned();
    }
    let chat: Vec<&String> = listed
        .iter()
        .filter(|m| !NOT_CHAT.iter().any(|x| norm(m).contains(x)))
        .collect();
    for pref in MODEL_PREFERENCE {
        if let Some(m) = chat.iter().find(|m| norm(m).starts_with(pref)) {
            return Some((*m).clone());
        }
    }
    chat.first().map(|m| (*m).clone())
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .build()
        .expect("reqwest client")
}

/// The first server that answers and has a model to use. `Err` says,
/// per server, why not.
pub async fn probe(client: &reqwest::Client, spec: &LocalSpec) -> Result<Picked, String> {
    let mut why = Vec::new();
    for (name, url) in &spec.servers {
        let listed = match client
            .get(format!("{url}/api/tags"))
            .timeout(Duration::from_secs(3))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => match r.json::<Value>().await {
                Ok(v) => v["models"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|m| m["name"].as_str().map(String::from))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
                Err(e) => {
                    why.push(format!("{name}: {e}"));
                    continue;
                }
            },
            Ok(r) => {
                why.push(format!("{name}: HTTP {}", r.status()));
                continue;
            }
            Err(e) => {
                why.push(format!(
                    "{name}: not answering at {url}{}",
                    if e.is_connect() { "" } else { " (timeout)" }
                ));
                continue;
            }
        };
        match pick_model(&listed, &spec.model) {
            Some(model) => {
                return Ok(Picked {
                    server: name.clone(),
                    url: url.clone(),
                    model,
                });
            }
            None if spec.model.trim().is_empty() => {
                why.push(format!("{name}: no chat model listed"));
            }
            None => why.push(format!(
                "{name}: has no `{}` (it lists {})",
                spec.model,
                if listed.is_empty() {
                    "nothing".to_string()
                } else {
                    listed.join(", ")
                }
            )),
        }
    }
    Err(if why.is_empty() {
        "no local model server configured (Settings → work: local servers)".into()
    } else {
        why.join("; ")
    })
}

/// Start the agent on the current tokio runtime: probe, then serve
/// prompts until `Stop`.
pub fn spawn(spec: LocalSpec, events: mpsc::UnboundedSender<AgentEvent>) -> AgentHandle {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let client = http();
        match probe(&client, &spec).await {
            Ok(picked) => run(spec, picked, events.clone(), rx).await,
            Err(e) => {
                let _ = events.send(AgentEvent::Error(e));
            }
        }
        let _ = events.send(AgentEvent::Exited);
    });
    AgentHandle::new(tx)
}

/// The session loop on an already picked server. Emits `Started` first
/// and returns on `Stop`; the caller emits `Exited`.
pub async fn run(
    spec: LocalSpec,
    picked: Picked,
    events: mpsc::UnboundedSender<AgentEvent>,
    mut cmds: mpsc::UnboundedReceiver<AgentCmd>,
) {
    let mut s = Session {
        client: http(),
        spec,
        picked,
        events,
        messages: Vec::new(),
        next_tool: 1,
        always: HashSet::new(),
        used: crate::sweep::Stamp::new(Instant::now()),
    };
    s.messages
        .push(json!({"role": "system", "content": s.system_prompt()}));
    s.emit(AgentEvent::Started {
        agent: s.picked.label(),
    });
    loop {
        match cmds.recv().await {
            None | Some(AgentCmd::Stop) => break,
            Some(AgentCmd::Prompt(text)) => {
                s.used.touch(Instant::now());
                s.messages.push(json!({"role": "user", "content": text}));
                if let Flow::Stop = s.turn(&mut cmds).await {
                    break;
                }
                s.used.touch(Instant::now());
            }
            Some(AgentCmd::Sweep) => {
                sweep(&mut s.messages, &s.used, Instant::now());
            }
            // Nothing is running: nothing to cancel or answer.
            Some(AgentCmd::Cancel) | Some(AgentCmd::Answer { .. }) => {}
        }
    }
}

/// Bytes of conversation kept for the model, about. Past it, the
/// results of older tool calls become [`STUB`]s (oldest first, the
/// last [`KEEP_TURNS`] turns last), then the oldest whole turns go.
/// The turn in flight is never cut: [`MAX_ROUNDS`] × [`OUTPUT_CAP`]
/// bounds it.
pub const MESSAGES_CAP: usize = 512 * 1024;
/// The last turns kept whole while [`MESSAGES_CAP`] allows.
pub const KEEP_TURNS: usize = 2;
/// What a released tool result says instead.
pub const STUB: &str =
    "(this output was released to save memory; call the tool again if you need it)";
const NOTE_START: &str = "(earlier turns of this conversation were released to save memory: ";

/// About what a message costs (its text, its tool calls).
fn size(m: &Value) -> usize {
    m["content"].as_str().map_or(0, str::len)
        + m.get("tool_calls").map_or(0, |t| t.to_string().len())
        + 32
}

/// A tool result becomes the stub (its message, and so the pairing
/// with the call before it, stays). `true` when it changed.
fn stub(m: &mut Value) -> bool {
    if m["role"] != "tool" || m["content"] == STUB {
        return false;
    }
    m["content"] = Value::String(STUB.into());
    true
}

/// Where each turn starts: the user's messages.
fn turn_starts(messages: &[Value]) -> Vec<usize> {
    messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m["role"] == "user")
        .map(|(i, _)| i)
        .collect()
}

/// The conversation within `cap` bytes (see [`MESSAGES_CAP`]): the
/// system prompt stays, the last `keep_turns` turns stay whole while
/// they fit, the turn in flight always does. A dropped turn goes whole
/// (the user's message and everything that answered it), so every tool
/// call keeps its results after it; a system line after the prompt
/// says how many went.
pub fn compact(messages: &mut Vec<Value>, cap: usize, keep_turns: usize) {
    let mut total: usize = messages.iter().map(size).sum();
    if total <= cap {
        return;
    }
    let starts = turn_starts(messages);
    let Some(&current) = starts.last() else {
        return;
    };
    let keep_from = starts[starts.len().saturating_sub(keep_turns.max(1))];
    for range in [1..keep_from, keep_from..current] {
        for i in range {
            if total <= cap {
                return;
            }
            let before = size(&messages[i]);
            if stub(&mut messages[i]) {
                total = total - before + size(&messages[i]);
            }
        }
    }
    let mut dropped = 0;
    while total > cap {
        let starts = turn_starts(messages);
        let [a, b, ..] = starts[..] else { break };
        total -= messages[a..b].iter().map(size).sum::<usize>();
        messages.drain(a..b);
        dropped += 1;
    }
    if dropped > 0 {
        let before = messages
            .get(1)
            .filter(|m| m["role"] == "system")
            .and_then(|m| m["content"].as_str()?.strip_prefix(NOTE_START))
            .and_then(|r| r.split(' ').next()?.parse::<usize>().ok());
        let note = |n: usize| {
            json!({"role": "system", "content": format!(
                "{NOTE_START}{n} turn{}; the story's stored transcript keeps them)",
                if n == 1 { "" } else { "s" }
            )})
        };
        match before {
            Some(n) => messages[1] = note(n + dropped),
            None => messages.insert(1, note(dropped)),
        }
    }
}

/// The age rule at `now` for a conversation last prompted at `used`:
/// a day unused, [`release_idle`]. `true` when something went.
pub fn sweep(messages: &mut Vec<Value>, used: &crate::sweep::Stamp, now: Instant) -> bool {
    used.stale(now) && release_idle(messages)
}

/// A conversation nobody used for a day ([`crate::sweep`]): every tool
/// result becomes the stub; the prompts and replies stay.
pub fn release_idle(messages: &mut Vec<Value>) -> bool {
    let mut any = false;
    for m in messages.iter_mut() {
        any |= stub(m);
    }
    messages.shrink_to_fit();
    any
}

/// How a turn, a wait or a tool ended.
enum Flow {
    Go,
    Cancelled,
    Stop,
}

struct Session {
    client: reqwest::Client,
    spec: LocalSpec,
    picked: Picked,
    events: mpsc::UnboundedSender<AgentEvent>,
    /// The conversation, the wire's own shape, within [`MESSAGES_CAP`]
    /// ([`compact`] before every request; [`release_idle`] after a day
    /// unused).
    messages: Vec<Value>,
    next_tool: u64,
    /// Tools the user allowed "always" this session.
    always: HashSet<String>,
    /// The last prompt (for the age rule).
    used: crate::sweep::Stamp,
}

/// A turn stops after this many tool rounds.
const MAX_ROUNDS: usize = 60;
/// Tool output handed back to the model is cut here.
const OUTPUT_CAP: usize = 16 * 1024;

impl Session {
    fn emit(&self, ev: AgentEvent) {
        let _ = self.events.send(ev);
    }

    fn root(&self) -> &Path {
        &self.spec.roots[0]
    }

    fn system_prompt(&self) -> String {
        let mut s = String::from(
            "You are a careful coding agent working in the story's repositories, as they are.\n\
             Use the tools: read_file, list_files, search, write_file, run. Read before you change.\n\
             Make small, verified changes; run the repo's own tests with `run`; never switch branches, commit or push.\n\
             Relative paths are from the working directory below. When done, say what you changed, file by file.\n\n",
        );
        s.push_str(&format!("Working directory: {}\n", self.root().display()));
        if self.spec.roots.len() > 1 {
            s.push_str("Other repositories you may touch (use absolute paths there):\n");
            for r in &self.spec.roots[1..] {
                s.push_str(&format!("- {}\n", r.display()));
            }
        }
        s
    }

    /// One prompt: ask, run the tools it calls, ask again, until the
    /// model answers in text.
    async fn turn(&mut self, cmds: &mut mpsc::UnboundedReceiver<AgentCmd>) -> Flow {
        let (mut in_tok, mut out_tok) = (0u64, 0u64);
        for _ in 0..MAX_ROUNDS {
            let reply = match self.ask(cmds).await {
                Ok(Asked::Reply(r)) => r,
                Ok(Asked::Cancelled) => {
                    self.done("cancelled", in_tok, out_tok);
                    return Flow::Cancelled;
                }
                Ok(Asked::Stop) => return Flow::Stop,
                Err(e) => {
                    self.emit(AgentEvent::Error(e));
                    self.done("error", in_tok, out_tok);
                    return Flow::Go;
                }
            };
            in_tok += reply.input_tokens;
            out_tok += reply.output_tokens;
            let mut assistant = json!({"role": "assistant", "content": reply.content});
            if !reply.tool_calls.is_empty() {
                assistant["tool_calls"] = Value::Array(reply.tool_calls.clone());
            }
            self.messages.push(assistant);
            if reply.tool_calls.is_empty() {
                self.done("end_turn", in_tok, out_tok);
                return Flow::Go;
            }
            for call in &reply.tool_calls {
                let name = call["function"]["name"].as_str().unwrap_or("").to_string();
                let args = call["function"]["arguments"].clone();
                let args = match args {
                    Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
                    v => v,
                };
                let (output, flow) = self.call(&name, &args, cmds).await;
                self.messages.push(json!({
                    "role": "tool",
                    "tool_name": name,
                    "content": output,
                }));
                match flow {
                    Flow::Go => {}
                    Flow::Cancelled => {
                        self.done("cancelled", in_tok, out_tok);
                        return Flow::Cancelled;
                    }
                    Flow::Stop => return Flow::Stop,
                }
            }
        }
        self.emit(AgentEvent::Error(format!(
            "stopped after {MAX_ROUNDS} tool rounds without a final answer"
        )));
        self.done("max_turn_requests", in_tok, out_tok);
        Flow::Go
    }

    fn done(&self, reason: &str, input: u64, output: u64) {
        self.emit(AgentEvent::TurnDone {
            stop_reason: reason.into(),
            input_tokens: Some(input),
            output_tokens: Some(output),
        });
    }

    /// Stream one reply; text and thoughts go out as they arrive.
    async fn ask(&mut self, cmds: &mut mpsc::UnboundedReceiver<AgentCmd>) -> Result<Asked, String> {
        compact(&mut self.messages, MESSAGES_CAP, KEEP_TURNS);
        let body = json!({
            "model": self.picked.model,
            "messages": self.messages,
            "tools": tools(),
            "stream": true,
        });
        let send = self
            .client
            .post(format!("{}/api/chat", self.picked.url))
            .json(&body)
            .send();
        tokio::pin!(send);
        let mut resp = loop {
            tokio::select! {
                r = &mut send => break r.map_err(|e| format!("{}: {e}", self.picked.server))?,
                cmd = cmds.recv() => match cmd {
                    None | Some(AgentCmd::Stop) => return Ok(Asked::Stop),
                    Some(AgentCmd::Cancel) => return Ok(Asked::Cancelled),
                    Some(AgentCmd::Prompt(_)) => self.busy(),
                    Some(AgentCmd::Answer { .. }) | Some(AgentCmd::Sweep) => {}
                },
            }
        };
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!(
                "{} answered HTTP {status}: {}",
                self.picked.server,
                text.chars().take(300).collect::<String>()
            ));
        }
        let mut reply = Reply::default();
        let mut buf: Vec<u8> = Vec::new();
        loop {
            let chunk = tokio::select! {
                c = resp.chunk() => c.map_err(|e| format!("{} stream: {e}", self.picked.server))?,
                cmd = cmds.recv() => match cmd {
                    None | Some(AgentCmd::Stop) => return Ok(Asked::Stop),
                    Some(AgentCmd::Cancel) => return Ok(Asked::Cancelled),
                    Some(AgentCmd::Prompt(_)) => { self.busy(); continue; }
                    Some(AgentCmd::Answer { .. }) | Some(AgentCmd::Sweep) => continue,
                },
            };
            let Some(bytes) = chunk else { break };
            buf.extend_from_slice(&bytes);
            while let Some(nl) = buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = buf.drain(..=nl).collect();
                let line = String::from_utf8_lossy(&line);
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let v: Value = match serde_json::from_str(line) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if let Some(e) = v["error"].as_str() {
                    return Err(format!("{}: {e}", self.picked.server));
                }
                self.take_chunk(&v, &mut reply);
            }
        }
        if !buf.is_empty()
            && let Ok(v) = serde_json::from_slice::<Value>(&buf)
        {
            self.take_chunk(&v, &mut reply);
        }
        Ok(Asked::Reply(reply))
    }

    fn take_chunk(&self, v: &Value, reply: &mut Reply) {
        let msg = &v["message"];
        if let Some(t) = msg["thinking"].as_str()
            && !t.is_empty()
        {
            self.emit(AgentEvent::Thought(t.to_string()));
        }
        if let Some(t) = msg["content"].as_str()
            && !t.is_empty()
        {
            reply.content.push_str(t);
            self.emit(AgentEvent::Text(t.to_string()));
        }
        if let Some(calls) = msg["tool_calls"].as_array() {
            reply.tool_calls.extend(calls.iter().cloned());
        }
        if v["done"].as_bool() == Some(true) {
            reply.input_tokens += v["prompt_eval_count"].as_u64().unwrap_or(0);
            reply.output_tokens += v["eval_count"].as_u64().unwrap_or(0);
        }
    }

    fn busy(&self) {
        self.emit(AgentEvent::Error(
            "the agent is still working; cancel first".into(),
        ));
    }

    /// Run one tool call: announce it, ask if it changes anything,
    /// do it, report. Returns what the model gets back.
    async fn call(
        &mut self,
        name: &str,
        args: &Value,
        cmds: &mut mpsc::UnboundedReceiver<AgentCmd>,
    ) -> (String, Flow) {
        let id = format!("t{}", self.next_tool);
        self.next_tool += 1;
        let (kind, title, locations) = describe(name, args);
        self.emit(AgentEvent::ToolCall {
            id: id.clone(),
            title: title.clone(),
            kind: kind.into(),
            status: "pending".into(),
            locations: locations.clone(),
        });
        let needs_ok = matches!(name, "write_file" | "run");
        if needs_ok && !self.spec.auto_approve && !self.always.contains(name) {
            let diffs = if name == "write_file" {
                self.write_diff(args)
            } else {
                Vec::new()
            };
            match self.permission(&id, &title, diffs, cmds).await {
                Verdict::Allow => {}
                Verdict::Always => {
                    self.always.insert(name.to_string());
                }
                Verdict::Reject => {
                    self.update(&id, "completed", None, "rejected by the user");
                    return ("The user rejected this call. Do not retry it; explain or choose another way.".into(), Flow::Go);
                }
                Verdict::Cancelled => {
                    self.update(&id, "failed", None, "cancelled");
                    return ("cancelled".into(), Flow::Cancelled);
                }
                Verdict::Stop => return ("stopped".into(), Flow::Stop),
            }
        }
        let result = match name {
            "read_file" => self.read_file(args),
            "list_files" => self.list_files(args),
            "search" => self.search(args),
            "write_file" => self.write_file(args),
            "run" => return self.run_command(&id, args, cmds).await,
            other => Err(format!("unknown tool `{other}`")),
        };
        match result {
            Ok((out, diffs)) => {
                self.update(&id, "completed", Some(diffs), &out);
                (cap(out), Flow::Go)
            }
            Err(e) => {
                self.update(&id, "failed", None, &e);
                (format!("error: {e}"), Flow::Go)
            }
        }
    }

    fn update(&self, id: &str, status: &str, diffs: Option<Vec<DiffSummary>>, output: &str) {
        self.emit(AgentEvent::ToolUpdate {
            id: id.into(),
            title: None,
            kind: None,
            status: Some(status.into()),
            locations: Vec::new(),
            diffs: diffs.unwrap_or_default(),
            output: Some(output.chars().take(2000).collect()),
        });
    }

    /// Ask the user; `request` is the call id, as the answer carries it.
    async fn permission(
        &self,
        id: &str,
        title: &str,
        diffs: Vec<DiffSummary>,
        cmds: &mut mpsc::UnboundedReceiver<AgentCmd>,
    ) -> Verdict {
        let request = json!({"toolCallId": id});
        self.emit(AgentEvent::Permission {
            request: request.clone(),
            title: title.into(),
            diffs,
            options: vec![
                PermOption {
                    id: "allow".into(),
                    name: "Allow".into(),
                    kind: "allow_once".into(),
                },
                PermOption {
                    id: "always".into(),
                    name: "Allow for this session".into(),
                    kind: "allow_always".into(),
                },
                PermOption {
                    id: "reject".into(),
                    name: "Reject".into(),
                    kind: "reject_once".into(),
                },
            ],
        });
        loop {
            match cmds.recv().await {
                None | Some(AgentCmd::Stop) => return Verdict::Stop,
                Some(AgentCmd::Cancel) => return Verdict::Cancelled,
                Some(AgentCmd::Prompt(_)) => self.busy(),
                Some(AgentCmd::Sweep) => {}
                Some(AgentCmd::Answer {
                    request: r,
                    option_id,
                }) => {
                    if r != request {
                        continue;
                    }
                    return match option_id.as_str() {
                        "allow" => Verdict::Allow,
                        "always" => Verdict::Always,
                        _ => Verdict::Reject,
                    };
                }
            }
        }
    }

    // ---- tools ----

    /// `path` inside one of the roots (relative = the first root).
    fn resolve(&self, path: &str) -> Result<PathBuf, String> {
        resolve_in(&self.spec.roots, path)
    }

    fn read_file(&self, args: &Value) -> Result<(String, Vec<DiffSummary>), String> {
        let path = self.resolve(str_arg(args, "path")?)?;
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let start = args["start_line"].as_u64().unwrap_or(1).max(1) as usize;
        let end = args["end_line"].as_u64().map(|e| e as usize);
        let lines: Vec<&str> = text.lines().collect();
        let end = end.unwrap_or(lines.len()).min(lines.len());
        if start > end {
            return Ok((
                format!("(empty: the file has {} lines)", lines.len()),
                Vec::new(),
            ));
        }
        let mut out = String::new();
        for (i, l) in lines[start - 1..end].iter().enumerate() {
            out.push_str(&format!("{:>5}  {l}\n", start + i));
        }
        if end < lines.len() {
            out.push_str(&format!(
                "… {} more lines (ask with start_line)\n",
                lines.len() - end
            ));
        }
        Ok((out, Vec::new()))
    }

    fn list_files(&self, args: &Value) -> Result<(String, Vec<DiffSummary>), String> {
        let dir = self.resolve(args["path"].as_str().unwrap_or("."))?;
        let mut out = Vec::new();
        walk(&dir, &dir, 0, &mut out);
        let n = out.len();
        out.truncate(400);
        let mut text = out.join("\n");
        if n > 400 {
            text.push_str(&format!("\n… {} more (list a subdirectory)", n - 400));
        }
        if text.is_empty() {
            text = "(empty)".into();
        }
        Ok((text, Vec::new()))
    }

    fn search(&self, args: &Value) -> Result<(String, Vec<DiffSummary>), String> {
        let pat = str_arg(args, "pattern")?;
        let re = regex::RegexBuilder::new(pat)
            .case_insensitive(true)
            .build()
            .map_err(|e| format!("bad pattern: {e}"))?;
        let dir = self.resolve(args["path"].as_str().unwrap_or("."))?;
        let mut files = Vec::new();
        walk(&dir, &dir, 0, &mut files);
        let mut hits = Vec::new();
        'files: for rel in files {
            if rel.ends_with('/') {
                continue;
            }
            let p = dir.join(&rel);
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            for (i, line) in text.lines().enumerate() {
                if re.is_match(line) {
                    hits.push(format!(
                        "{rel}:{}: {}",
                        i + 1,
                        line.trim().chars().take(200).collect::<String>()
                    ));
                    if hits.len() >= 100 {
                        hits.push("… more; narrow the pattern or the path".into());
                        break 'files;
                    }
                }
            }
        }
        if hits.is_empty() {
            hits.push("(no match)".into());
        }
        Ok((hits.join("\n"), Vec::new()))
    }

    fn write_diff(&self, args: &Value) -> Vec<DiffSummary> {
        let Ok(path) = str_arg(args, "path") else {
            return Vec::new();
        };
        let Ok(full) = self.resolve(path) else {
            return Vec::new();
        };
        vec![DiffSummary {
            path: full.display().to_string(),
            old_text: std::fs::read_to_string(&full).ok(),
            new_text: args["content"].as_str().unwrap_or("").to_string(),
        }]
    }

    fn write_file(&self, args: &Value) -> Result<(String, Vec<DiffSummary>), String> {
        let path = self.resolve(str_arg(args, "path")?)?;
        let content = args["content"].as_str().unwrap_or("");
        let diffs = self.write_diff(args);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&path, content).map_err(|e| format!("{}: {e}", path.display()))?;
        self.emit(AgentEvent::FileWritten(path.clone()));
        Ok((
            format!(
                "wrote {} ({} lines)",
                path.display(),
                content.lines().count()
            ),
            diffs,
        ))
    }

    /// `sh -c command` in the working directory, output captured, two
    /// minutes at most; a cancel kills it.
    async fn run_command(
        &mut self,
        id: &str,
        args: &Value,
        cmds: &mut mpsc::UnboundedReceiver<AgentCmd>,
    ) -> (String, Flow) {
        let command = match str_arg(args, "command") {
            Ok(c) => c.to_string(),
            Err(e) => {
                self.update(id, "failed", None, &e);
                return (format!("error: {e}"), Flow::Go);
            }
        };
        let cwd = match args["cwd"].as_str() {
            Some(c) => match self.resolve(c) {
                Ok(p) => p,
                Err(e) => {
                    self.update(id, "failed", None, &e);
                    return (format!("error: {e}"), Flow::Go);
                }
            },
            None => self.root().to_path_buf(),
        };
        self.update(id, "in_progress", None, "");
        let child = tokio::process::Command::new("sh")
            .arg("-c")
            .arg(&command)
            .current_dir(&cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .output();
        tokio::pin!(child);
        let timeout = tokio::time::sleep(Duration::from_secs(120));
        tokio::pin!(timeout);
        loop {
            tokio::select! {
                r = &mut child => {
                    return match r {
                        Ok(o) => {
                            let mut out = String::from_utf8_lossy(&o.stdout).to_string();
                            let err = String::from_utf8_lossy(&o.stderr);
                            if !err.trim().is_empty() {
                                out.push_str("\n[stderr]\n");
                                out.push_str(&err);
                            }
                            let status = o.status.code().map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
                            let out = cap(out);
                            let text = format!("exit {status}\n{out}");
                            self.update(id, if o.status.success() { "completed" } else { "failed" }, None, &text);
                            (text, Flow::Go)
                        }
                        Err(e) => {
                            self.update(id, "failed", None, &e.to_string());
                            (format!("error: {e}"), Flow::Go)
                        }
                    };
                }
                _ = &mut timeout => {
                    self.update(id, "failed", None, "killed after 120 s");
                    return ("error: killed after 120 s; run something shorter or in the background".into(), Flow::Go);
                }
                cmd = cmds.recv() => match cmd {
                    None | Some(AgentCmd::Stop) => return ("stopped".into(), Flow::Stop),
                    Some(AgentCmd::Cancel) => {
                        self.update(id, "failed", None, "cancelled");
                        return ("cancelled".into(), Flow::Cancelled);
                    }
                    Some(AgentCmd::Prompt(_)) => self.busy(),
                    Some(AgentCmd::Answer { .. }) | Some(AgentCmd::Sweep) => {}
                },
            }
        }
    }
}

enum Asked {
    Reply(Reply),
    Cancelled,
    Stop,
}

#[derive(Default)]
struct Reply {
    content: String,
    tool_calls: Vec<Value>,
    input_tokens: u64,
    output_tokens: u64,
}

enum Verdict {
    Allow,
    Always,
    Reject,
    Cancelled,
    Stop,
}

/// The tools offered, the wire's shape.
pub fn tools() -> Value {
    json!([
        {"type": "function", "function": {
            "name": "read_file",
            "description": "Read a text file, numbered lines; optionally a line range.",
            "parameters": {"type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "start_line": {"type": "integer"},
                    "end_line": {"type": "integer"}},
                "required": ["path"]}}},
        {"type": "function", "function": {
            "name": "list_files",
            "description": "List files under a directory (recursive, build and dependency directories skipped).",
            "parameters": {"type": "object",
                "properties": {"path": {"type": "string"}},
                "required": []}}},
        {"type": "function", "function": {
            "name": "search",
            "description": "Search file contents with a regular expression (case-insensitive); hits as path:line: text.",
            "parameters": {"type": "object",
                "properties": {"pattern": {"type": "string"}, "path": {"type": "string"}},
                "required": ["pattern"]}}},
        {"type": "function", "function": {
            "name": "write_file",
            "description": "Create or overwrite a text file with the given full content.",
            "parameters": {"type": "object",
                "properties": {"path": {"type": "string"}, "content": {"type": "string"}},
                "required": ["path", "content"]}}},
        {"type": "function", "function": {
            "name": "run",
            "description": "Run a shell command in the working directory (or cwd) and return its output; 120 s limit.",
            "parameters": {"type": "object",
                "properties": {"command": {"type": "string"}, "cwd": {"type": "string"}},
                "required": ["command"]}}}
    ])
}

/// kind, title and locations for the activity view.
fn describe(name: &str, args: &Value) -> (&'static str, String, Vec<String>) {
    let path = args["path"].as_str().unwrap_or("");
    match name {
        "read_file" => ("read", format!("read {path}"), vec![path.to_string()]),
        "list_files" => (
            "search",
            format!("list {}", if path.is_empty() { "." } else { path }),
            Vec::new(),
        ),
        "search" => (
            "search",
            format!("search /{}/", args["pattern"].as_str().unwrap_or("")),
            Vec::new(),
        ),
        "write_file" => ("edit", format!("write {path}"), vec![path.to_string()]),
        "run" => (
            "execute",
            format!("run `{}`", args["command"].as_str().unwrap_or("")),
            Vec::new(),
        ),
        other => ("other", other.to_string(), Vec::new()),
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("`{key}` is required"))
}

fn cap(mut s: String) -> String {
    if s.len() > OUTPUT_CAP {
        let cut = (0..=OUTPUT_CAP)
            .rev()
            .find(|&i| s.is_char_boundary(i))
            .unwrap_or(0);
        s.truncate(cut);
        s.push_str("\n… (cut)");
    }
    s
}

/// `path` under one of `roots`: relative to the first, or absolute
/// inside any. Symlinks are resolved on the existing part so `..` and
/// links cannot leave.
pub fn resolve_in(roots: &[PathBuf], path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path.trim());
    let full = if p.is_absolute() { p } else { roots[0].join(p) };
    // Canonicalize what exists (the file, else its parent) to compare.
    let existing = if full.exists() {
        full.canonicalize().map_err(|e| e.to_string())?
    } else {
        let parent = full.parent().ok_or("no parent")?;
        let base = parent
            .canonicalize()
            .map_err(|_| format!("{}: no such directory", parent.display()))?;
        base.join(full.file_name().ok_or("no file name")?)
    };
    for r in roots {
        if let Ok(root) = r.canonicalize()
            && existing.starts_with(&root)
        {
            return Ok(existing);
        }
    }
    Err(format!(
        "{} is outside the story's repositories",
        full.display()
    ))
}

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    ".venv",
    "venv",
    "dist",
    "build",
    "__pycache__",
    ".next",
    "coverage",
    ".turbo",
    ".cache",
    ".idea",
    ".vscode",
];

fn walk(base: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 8 || out.len() > 2000 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        let p = e.path();
        let rel = p.strip_prefix(base).unwrap_or(&p).display().to_string();
        if p.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            out.push(format!("{rel}/"));
            walk(base, &p, depth + 1, out);
        } else {
            out.push(rel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn servers_parse_as_name_eq_url() {
        assert_eq!(
            parse_server(" aalpaca = http://127.0.0.1:11435/ "),
            Some(("aalpaca".into(), "http://127.0.0.1:11435".into()))
        );
        assert_eq!(
            parse_server("http://127.0.0.1:11434"),
            Some(("11434".into(), "http://127.0.0.1:11434".into()))
        );
        assert_eq!(parse_server("ollama=localhost:11434"), None);
        assert_eq!(parse_server(""), None);
    }

    #[test]
    fn model_pick_prefers_coding_models_and_matches_either_spelling() {
        let aalpaca = s(&[
            "gemma4-31b",
            "nomic-embed-text",
            "whisper-large-v3-turbo",
            "qwen3-30b-a3b",
            "llama3.1-8b",
        ]);
        let ollama = s(&[
            "qwen2.5vl:7b",
            "llama3.2:3b",
            "qwen3:30b-a3b",
            "nomic-embed-text:latest",
        ]);
        assert_eq!(pick_model(&aalpaca, "").as_deref(), Some("qwen3-30b-a3b"));
        assert_eq!(pick_model(&ollama, "").as_deref(), Some("qwen3:30b-a3b"));
        assert_eq!(
            pick_model(&ollama, "qwen3-30b-a3b").as_deref(),
            Some("qwen3:30b-a3b")
        );
        assert_eq!(
            pick_model(&aalpaca, "qwen3:30b-a3b").as_deref(),
            Some("qwen3-30b-a3b")
        );
        assert_eq!(pick_model(&aalpaca, "nope"), None);
        assert_eq!(pick_model(&s(&["nomic-embed-text"]), ""), None);
        assert_eq!(
            pick_model(&s(&["mistral:7b"]), "").as_deref(),
            Some("mistral:7b")
        );
    }

    #[test]
    fn paths_stay_inside_the_roots() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        std::fs::write(a.path().join("x.rs"), "").unwrap();
        std::fs::create_dir(a.path().join("src")).unwrap();
        let roots = vec![a.path().to_path_buf(), b.path().to_path_buf()];
        let ac = a.path().canonicalize().unwrap();
        assert_eq!(resolve_in(&roots, "x.rs").unwrap(), ac.join("x.rs"));
        assert_eq!(
            resolve_in(&roots, "src/new.rs").unwrap(),
            ac.join("src/new.rs")
        );
        assert!(resolve_in(&roots, &b.path().join("y").display().to_string()).is_ok());
        assert!(resolve_in(&roots, "../outside").is_err());
        assert!(resolve_in(&roots, "/etc/passwd").is_err());
        assert!(resolve_in(&roots, "nodir/new.rs").is_err());
    }

    /// A conversation of `turns` turns, each a prompt, a reply calling
    /// three tools, their results (`out` bytes each) and an answer.
    fn conversation(turns: usize, out: usize, prompt: usize) -> Vec<Value> {
        let mut m = vec![json!({"role": "system", "content": "the system prompt"})];
        for t in 0..turns {
            m.push(
                json!({"role": "user", "content": format!("prompt {t} {}", "p".repeat(prompt))}),
            );
            let calls: Vec<Value> = (0..3)
                .map(|k| json!({"function": {"name": "read_file", "arguments": {"path": format!("f{t}-{k}")}}}))
                .collect();
            m.push(json!({"role": "assistant", "content": "", "tool_calls": calls}));
            for k in 0..3 {
                m.push(json!({"role": "tool", "tool_name": "read_file",
                    "content": format!("{t}-{k}:{}", "o".repeat(out))}));
            }
            m.push(json!({"role": "assistant", "content": format!("answer {t}")}));
        }
        m
    }

    fn total(m: &[Value]) -> usize {
        m.iter().map(size).sum()
    }

    /// Every assistant message that calls tools is followed by one
    /// result per call (the wire pairs them by order).
    fn paired(m: &[Value]) -> bool {
        m.iter().enumerate().all(|(i, a)| {
            let n = a["tool_calls"].as_array().map_or(0, Vec::len);
            (1..=n).all(|k| m.get(i + k).is_some_and(|t| t["role"] == "tool"))
        })
    }

    #[test]
    fn the_conversation_stays_within_its_bound_and_keeps_the_last_turns_whole() {
        let mut m = conversation(40, OUTPUT_CAP, 10);
        assert!(total(&m) > MESSAGES_CAP);
        compact(&mut m, MESSAGES_CAP, KEEP_TURNS);
        assert!(total(&m) <= MESSAGES_CAP, "{}", total(&m));
        assert_eq!(m[0]["content"], "the system prompt");
        assert!(paired(&m));
        // Only stubs: no turn was dropped, every prompt is there.
        assert_eq!(m.iter().filter(|x| x["role"] == "user").count(), 40);
        // The last two turns are whole; older results are stubs.
        let starts = turn_starts(&m);
        let recent = &m[starts[starts.len() - 2]..];
        assert!(recent.iter().all(|x| x["content"] != STUB));
        assert_eq!(m[3]["content"], STUB);
    }

    #[test]
    fn when_stubs_are_not_enough_the_oldest_turns_go_whole_and_it_says_so() {
        // Long prompts: stubbing results cannot make room.
        let mut m = conversation(20, 100, 60 * 1024);
        compact(&mut m, MESSAGES_CAP, KEEP_TURNS);
        assert!(total(&m) <= MESSAGES_CAP, "{}", total(&m));
        assert!(paired(&m));
        assert_eq!(m[0]["content"], "the system prompt");
        let note = m[1]["content"].as_str().unwrap();
        assert!(note.starts_with(NOTE_START), "{note}");
        let left = m.iter().filter(|x| x["role"] == "user").count();
        assert!(note.contains(&format!("{} turns", 20 - left)), "{note}");
        // The newest turn is always there, the latest answer last.
        assert_eq!(m.last().unwrap()["content"], "answer 19");
        // Again: the note counts on.
        m.extend(conversation(3, 100, 60 * 1024).into_iter().skip(1));
        compact(&mut m, MESSAGES_CAP, KEEP_TURNS);
        let again = m[1]["content"].as_str().unwrap().to_string();
        let left2 = m.iter().filter(|x| x["role"] == "user").count();
        assert!(again.contains(&format!("{} turns", 23 - left2)), "{again}");
        assert_eq!(m.iter().filter(|x| x["role"] == "system").count(), 2);
    }

    #[test]
    fn a_conversation_unused_for_a_day_releases_its_tool_results_and_a_used_one_stays() {
        let h = Duration::from_secs(3600);
        let t0 = Instant::now();
        let mut m = conversation(3, 1000, 10);
        let used = crate::sweep::Stamp::new(t0);
        assert!(!sweep(&mut m, &used, t0 + 23 * h));
        assert!(
            m.iter().all(|x| x["content"] != STUB),
            "kept within the day"
        );
        assert!(sweep(&mut m, &used, t0 + 25 * h));
        let tools: Vec<&Value> = m.iter().filter(|x| x["role"] == "tool").collect();
        assert_eq!(tools.len(), 9, "the pairing stays");
        assert!(tools.iter().all(|x| x["content"] == STUB));
        assert!(m.iter().any(|x| x["content"] == "answer 2"), "replies stay");
        assert!(paired(&m));
    }

    #[test]
    fn tool_descriptions_name_the_target() {
        assert_eq!(
            describe("write_file", &json!({"path": "a.rs"})),
            ("edit", "write a.rs".into(), vec!["a.rs".into()])
        );
        assert_eq!(describe("run", &json!({"command": "ls"})).1, "run `ls`");
        assert_eq!(tools().as_array().unwrap().len(), 5);
    }
}
