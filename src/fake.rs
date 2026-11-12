//! Stand-ins for tests: `issei fake listen <port>`, `fake exit <code>`,
//! `fake hang` play apps; `fake acp` plays an ACP coding agent; `fake
//! ollama` plays a local model server. Hidden from `--help`.

use std::{net::TcpListener, thread, time::Duration};

use clap::Subcommand;

#[derive(Subcommand, Debug)]
pub enum Fake {
    /// Open a TCP port (after an optional delay) and serve forever.
    /// `--debug-port` opens a debugger's port first (in this process, so
    /// in the app's group) that answers node's `GET /json/version`.
    Listen {
        port: u16,
        #[arg(long, default_value_t = 0)]
        after: u64,
        #[arg(long)]
        debug_port: Option<u16>,
    },
    /// Exit with `code` after an optional delay.
    Exit {
        code: i32,
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
    /// Never exit; with `--ignore-term`, survive SIGTERM.
    Hang {
        #[arg(long)]
        ignore_term: bool,
    },
    /// A scripted ACP agent on stdio: every prompt thinks, says hello,
    /// edits `ISSEI_FAKE.txt` in the cwd (asking permission with
    /// `--ask`), reports a plan and finishes. `--slow-ms` pauses before
    /// the edit so a cancel can land.
    Acp {
        #[arg(long)]
        ask: bool,
        #[arg(long, default_value_t = 0)]
        slow_ms: u64,
    },
    /// A scripted model server on the Ollama chat wire: lists one
    /// model; the first ask of a turn thinks and calls `write_file`
    /// on `ISSEI_FAKE.txt`, the ask after the tool result answers in
    /// text. A repo suggestion (`work::suggest`: no tools, the slug
    /// array asked for) is answered with the listed slugs the story
    /// names, plus `ghost-repo`, which no store has. Prints `fake: listening on <port>` first (`--port 0` picks
    /// a free one). `--slow-ms` pauses inside the final answer so a
    /// cancel can land.
    Ollama {
        #[arg(long, default_value_t = 0)]
        port: u16,
        #[arg(long, default_value_t = 0)]
        slow_ms: u64,
    },
    /// A scripted story API with its token endpoint: `POST /oauth2/token`
    /// (client credentials, client id `fake-id`) answers `fake-token`;
    /// `POST /story` with that bearer token and a body naming a key
    /// answers a Jira issue document for it; `GET /tokens` says how many
    /// tokens were issued. It is a Jira too: `GET /rest/api/2/myself`
    /// and `/rest/api/2/issue/<KEY>` under basic auth `fake-user` /
    /// `fake-jira-token` or bearer `fake-pat`; the issue `NOPE-<n>` is
    /// 404. For `story find`: `/serverInfo`, `/user/search` (users
    /// `fake-user` and `sam`) and a search over four issues (PAY-1..4),
    /// at `/search` as Server, or with `--cloud` at `/search/jql` (the
    /// old `/search` then answers 410) with account ids for assignees.
    /// Prints `fake: listening on <port>` first.
    Story {
        #[arg(long, default_value_t = 0)]
        port: u16,
        #[arg(long)]
        cloud: bool,
    },
    /// A scripted `kludge` CLI: `kg roots --json` lists
    /// `$ISSEI_FAKE_KLUDGE_ROOTS` (paths, `:`-separated) as indexed;
    /// `kg search - --repo R --k n --json` reads the query on stdin and
    /// answers the rows of `$ISSEI_FAKE_KLUDGE_HITS` (a JSON array of
    /// `{repo,path,start,end,snippet,score}`) whose repo is R, `n` of
    /// them; `config export config` prints `$ISSEI_FAKE_KLUDGE_CONFIG`.
    /// With `$ISSEI_FAKE_KLUDGE_FAIL` set, every call prints it on
    /// stderr and exits 1 (a kludge whose Keychain refused).
    Kludge {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

pub fn run(cmd: Fake) -> anyhow::Result<()> {
    match cmd {
        Fake::Listen {
            port,
            after,
            debug_port,
        } => {
            if let Some(dp) = debug_port {
                let l = TcpListener::bind(("127.0.0.1", dp))?;
                println!("fake: debugger listening on {dp}");
                thread::spawn(move || {
                    use std::io::{Read, Write};
                    for mut conn in l.incoming().flatten() {
                        let mut buf = [0u8; 512];
                        let n = conn.read(&mut buf).unwrap_or(0);
                        if buf[..n].starts_with(b"GET /json/version") {
                            let body = r#"{"Browser":"node.js/fake","Protocol-Version":"1.1"}"#;
                            let _ = write!(
                                conn,
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                                body.len()
                            );
                        }
                    }
                });
            }
            println!("fake: starting (listen on {port} after {after}ms)");
            thread::sleep(Duration::from_millis(after));
            let l = TcpListener::bind(("127.0.0.1", port))?;
            println!("fake: listening on {port}");
            for conn in l.incoming() {
                drop(conn);
            }
            Ok(())
        }
        Fake::Exit { code, after } => {
            println!("fake: exiting {code} after {after}ms");
            thread::sleep(Duration::from_millis(after));
            eprintln!("fake: bye");
            std::process::exit(code);
        }
        Fake::Acp { ask, slow_ms } => acp::run(ask, slow_ms),
        Fake::Ollama { port, slow_ms } => ollama::run(port, slow_ms),
        Fake::Story { port, cloud } => story::run(port, cloud),
        Fake::Kludge { args } => kludge::run(&args),
        Fake::Hang { ignore_term } => {
            if ignore_term {
                // SAFETY: setting a signal disposition to SIG_IGN.
                unsafe {
                    nix::sys::signal::signal(
                        nix::sys::signal::Signal::SIGTERM,
                        nix::sys::signal::SigHandler::SigIgn,
                    )?;
                }
                println!("fake: ignoring SIGTERM");
            }
            println!("fake: hanging");
            loop {
                thread::sleep(Duration::from_secs(3600));
            }
        }
    }
}

mod kludge {
    use std::io::Read;

    pub fn run(args: &[String]) -> anyhow::Result<()> {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        if let Ok(line) = std::env::var("ISSEI_FAKE_KLUDGE_FAIL") {
            eprintln!("{line}");
            std::process::exit(1);
        }
        match a.as_slice() {
            ["--version"] => println!("kludge 7.2.0-fake"),
            ["kg", "roots", "--json"] => {
                let roots: Vec<serde_json::Value> = std::env::var("ISSEI_FAKE_KLUDGE_ROOTS")
                    .unwrap_or_default()
                    .split(':')
                    .filter(|r| !r.is_empty())
                    .map(|r| serde_json::json!({"root": r, "indexed": true}))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&roots)?);
            }
            ["kg", "search", "-", "--repo", repo, "--k", k, "--json"] => {
                let mut query = String::new();
                std::io::stdin().read_to_string(&mut query)?;
                if query.is_empty() {
                    eprintln!("kludge: kg search -: nothing on stdin");
                    std::process::exit(2);
                }
                let k: usize = k.parse().unwrap_or(1);
                let hits: Vec<serde_json::Value> = serde_json::from_str(
                    &std::env::var("ISSEI_FAKE_KLUDGE_HITS").unwrap_or_else(|_| "[]".into()),
                )?;
                let mine: Vec<serde_json::Value> = hits
                    .into_iter()
                    .filter(|h| h["repo"].as_str() == Some(repo))
                    .take(k)
                    .collect();
                println!("{}", serde_json::to_string_pretty(&mine)?);
            }
            ["config", "export", "config"] => {
                print!(
                    "{}",
                    std::env::var("ISSEI_FAKE_KLUDGE_CONFIG").unwrap_or_default()
                );
            }
            other => {
                eprintln!("fake kludge: unknown call {other:?}");
                std::process::exit(2);
            }
        }
        Ok(())
    }
}

mod acp {
    //! The fake agent: blocking, one message per line, the same
    //! vocabulary a real agent uses (see `work::acp`).

    use std::{
        io::{BufRead, Write},
        sync::mpsc,
        time::{Duration, Instant},
    };

    use serde_json::{Value, json};

    struct Io {
        lines: mpsc::Receiver<String>,
        next_id: u64,
        cancelled: bool,
    }

    impl Io {
        fn send(&self, v: Value) {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{v}");
            let _ = out.flush();
        }

        fn notify(&self, update: Value) {
            self.send(json!({"jsonrpc": "2.0", "method": "session/update",
                "params": {"sessionId": "fake-1", "update": update}}));
        }

        fn chunk(&self, kind: &str, text: &str) {
            self.notify(json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}}));
        }

        /// Send a request and block until its response; a
        /// `session/cancel` seen meanwhile sets `cancelled`.
        fn request(&mut self, method: &str, params: Value) -> Option<Value> {
            let id = self.next_id;
            self.next_id += 1;
            self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
            loop {
                let line = self.lines.recv().ok()?;
                let v: Value = serde_json::from_str(&line).ok()?;
                if v["id"] == id {
                    return Some(v);
                }
                if v["method"] == "session/cancel" {
                    self.cancelled = true;
                }
            }
        }

        /// Pause, watching for a cancel.
        fn pause(&mut self, ms: u64) {
            let until = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < until {
                let left = until.saturating_duration_since(Instant::now());
                match self.lines.recv_timeout(left) {
                    Ok(line) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&line)
                            && v["method"] == "session/cancel"
                        {
                            self.cancelled = true;
                            return;
                        }
                    }
                    Err(_) => return,
                }
            }
        }
    }

    pub(super) fn run(ask: bool, slow_ms: u64) -> anyhow::Result<()> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(l) = line else { break };
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        let mut io = Io {
            lines: rx,
            next_id: 100,
            cancelled: false,
        };
        while let Ok(line) = io.lines.recv() {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let id = v["id"].clone();
            match v["method"].as_str() {
                Some("initialize") => io.send(json!({"jsonrpc": "2.0", "id": id, "result": {
                    "protocolVersion": 1, "agentCapabilities": {},
                    "agentInfo": {"name": "fake-acp", "version": "0"}}})),
                Some("session/new") => {
                    io.send(json!({"jsonrpc": "2.0", "id": id, "result": {"sessionId": "fake-1"}}))
                }
                Some("session/prompt") => {
                    let text = v["params"]["prompt"][0]["text"].as_str().unwrap_or("");
                    let stop = turn(&mut io, text, ask, slow_ms);
                    io.send(json!({"jsonrpc": "2.0", "id": id, "result": {
                        "stopReason": stop,
                        "usage": {"inputTokens": 10, "outputTokens": 5, "totalTokens": 15}}}));
                }
                Some("session/cancel") => {}
                Some(m) if !id.is_null() => io.send(json!({"jsonrpc": "2.0", "id": id,
                    "error": {"code": -32601, "message": format!("fake: no {m}")}})),
                _ => {}
            }
        }
        Ok(())
    }

    /// One scripted turn; the stop reason.
    fn turn(io: &mut Io, prompt: &str, ask: bool, slow_ms: u64) -> &'static str {
        io.cancelled = false;
        let head: String = prompt
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(40)
            .collect();
        io.chunk("agent_thought_chunk", &format!("thinking about: {head}"));
        io.chunk("agent_message_chunk", "Hello from fake. ");
        if slow_ms > 0 {
            io.pause(slow_ms);
            if io.cancelled {
                return "cancelled";
            }
        }
        let path = std::env::current_dir()
            .unwrap_or_default()
            .join("ISSEI_FAKE.txt");
        io.notify(json!({"sessionUpdate": "tool_call", "toolCallId": "t1",
            "title": "Edit ISSEI_FAKE.txt", "kind": "edit", "status": "pending",
            "locations": [{"path": path}]}));
        if ask {
            let Some(reply) = io.request("session/request_permission", json!({
                "sessionId": "fake-1",
                "toolCall": {"toolCallId": "t1", "title": "Edit ISSEI_FAKE.txt",
                    "content": [{"type": "diff", "path": path, "oldText": null, "newText": "written by fake acp\n"}]},
                "options": [
                    {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "reject", "name": "Reject", "kind": "reject_once"}]
            })) else {
                return "cancelled";
            };
            let outcome = &reply["result"]["outcome"];
            if outcome["outcome"] != "selected" || outcome["optionId"] != "allow" {
                io.notify(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "failed"}));
                io.chunk("agent_message_chunk", "You rejected the edit.");
                return if io.cancelled {
                    "cancelled"
                } else {
                    "end_turn"
                };
            }
        }
        io.notify(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "in_progress"}));
        let _ = io.request(
            "fs/write_text_file",
            json!({"sessionId": "fake-1", "path": path,
            "content": "written by fake acp\n"}),
        );
        io.notify(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed",
            "content": [{"type": "diff", "path": path, "oldText": null, "newText": "written by fake acp\n"}]}));
        io.notify(json!({"sessionUpdate": "plan", "entries": [
            {"content": "edit the file", "priority": "high", "status": "completed"},
            {"content": "report", "priority": "low", "status": "in_progress"}]}));
        io.chunk("agent_message_chunk", "Done.");
        if io.cancelled {
            "cancelled"
        } else {
            "end_turn"
        }
    }
}

mod ollama {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        thread,
        time::Duration,
    };

    use serde_json::{Value, json};

    pub fn run(port: u16, slow_ms: u64) -> anyhow::Result<()> {
        let l = TcpListener::bind(("127.0.0.1", port))?;
        println!("fake: listening on {}", l.local_addr()?.port());
        for conn in l.incoming() {
            let conn = conn?;
            thread::spawn(move || {
                let _ = serve(conn, slow_ms);
            });
        }
        Ok(())
    }

    fn serve(mut conn: TcpStream, slow_ms: u64) -> anyhow::Result<()> {
        let mut rd = BufReader::new(conn.try_clone()?);
        let mut line = String::new();
        rd.read_line(&mut line)?;
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
        let path = path.split('?').next().unwrap_or("/").to_string();
        let mut len = 0usize;
        loop {
            let mut h = String::new();
            if rd.read_line(&mut h)? == 0 || h.trim().is_empty() {
                break;
            }
            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0u8; len];
        rd.read_exact(&mut body)?;
        let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        match path.as_str() {
            "/api/tags" => {
                let b = json!({"models": [{"name": "fake-model"}, {"name": "nomic-embed-text"}]})
                    .to_string();
                write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                    b.len()
                )?;
            }
            "/api/chat" if is_suggestion(&req) => {
                let b = json!({
                    "model": "fake-model",
                    "message": {"role": "assistant", "content": suggestion(&req)},
                    "done": true,
                    "done_reason": "stop",
                })
                .to_string();
                write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                    b.len()
                )?;
            }
            "/api/chat" => {
                write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                )?;
                let last_role = req["messages"]
                    .as_array()
                    .and_then(|m| m.last())
                    .and_then(|m| m["role"].as_str())
                    .unwrap_or("")
                    .to_string();
                let has_tools = req["tools"].as_array().is_some_and(|t| !t.is_empty());
                if last_role == "tool" {
                    chunk(
                        &mut conn,
                        &json!({"message": {"role": "assistant", "content": "done: wrote "}}),
                    )?;
                    if slow_ms > 0 {
                        thread::sleep(Duration::from_millis(slow_ms));
                    }
                    chunk(
                        &mut conn,
                        &json!({"message": {"role": "assistant", "content": "ISSEI_FAKE.txt"},
                        "done": true, "done_reason": "stop", "prompt_eval_count": 20, "eval_count": 6}),
                    )?;
                } else if has_tools {
                    chunk(
                        &mut conn,
                        &json!({"message": {"role": "assistant", "content": "", "thinking": "I will write the file."}}),
                    )?;
                    chunk(
                        &mut conn,
                        &json!({"message": {"role": "assistant", "content": "", "tool_calls": [
                        {"function": {"name": "write_file", "arguments": {"path": "ISSEI_FAKE.txt", "content": "hello from the fake model\n"}}}]}}),
                    )?;
                    chunk(
                        &mut conn,
                        &json!({"message": {"role": "assistant", "content": ""},
                        "done": true, "done_reason": "stop", "prompt_eval_count": 10, "eval_count": 4}),
                    )?;
                } else {
                    chunk(
                        &mut conn,
                        &json!({"message": {"role": "assistant", "content": "no tools offered"},
                        "done": true, "done_reason": "stop"}),
                    )?;
                }
                conn.write_all(b"0\r\n\r\n")?;
            }
            _ => {
                write!(
                    conn,
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )?;
            }
        }
        conn.flush()?;
        Ok(())
    }

    /// A `work::suggest` request: no tools, the system message asks for
    /// the slug array.
    fn is_suggestion(req: &Value) -> bool {
        req["tools"].as_array().is_none_or(|t| t.is_empty())
            && req["messages"][0]["content"]
                .as_str()
                .is_some_and(|c| c.contains(crate::work::suggest::MARKER))
    }

    /// The slugs of the listed projects whose slug the story mentions,
    /// then one that is not listed (issei must drop it).
    fn suggestion(req: &Value) -> String {
        let user = req["messages"][1]["content"].as_str().unwrap_or("");
        let (story, projects) = user.split_once("Projects (JSON):").unwrap_or((user, "[]"));
        let story = story.to_ascii_lowercase();
        let listed: Vec<Value> = serde_json::from_str(projects.trim()).unwrap_or_default();
        let mut out: Vec<String> = listed
            .iter()
            .filter_map(|p| p["slug"].as_str())
            .filter(|slug| story.contains(&slug.to_ascii_lowercase()))
            .map(String::from)
            .collect();
        out.push("ghost-repo".into());
        format!("Here you go: {}", json!(out))
    }

    fn chunk(conn: &mut TcpStream, v: &Value) -> std::io::Result<()> {
        let line = format!("{v}\n");
        write!(conn, "{:x}\r\n{line}\r\n", line.len())?;
        conn.flush()
    }
}

mod story {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
    };

    use serde_json::{Value, json};

    pub fn run(port: u16, cloud: bool) -> anyhow::Result<()> {
        let l = TcpListener::bind(("127.0.0.1", port))?;
        println!("fake: listening on {}", l.local_addr()?.port());
        let tokens = Arc::new(AtomicUsize::new(0));
        for conn in l.incoming() {
            let conn = conn?;
            let tokens = tokens.clone();
            thread::spawn(move || {
                let _ = serve(conn, &tokens, cloud);
            });
        }
        Ok(())
    }

    /// `(username, account id, display name, email)`.
    const USERS: &[(&str, &str, &str, &str)] = &[
        (
            "fake-user",
            "5b10ac8d82e05b22cc7d4ef5",
            "Fake User",
            "fake-user@example.com",
        ),
        ("sam", "712020:0e6c5b7a-sam", "Sam Lee", "sam@example.com"),
    ];

    /// `(key, assignee username, status, done, updated)`.
    const ISSUES: &[(&str, &str, &str, bool, &str)] = &[
        (
            "PAY-1",
            "fake-user",
            "In Progress",
            false,
            "2026-11-10T09:00:00.000+0000",
        ),
        (
            "PAY-2",
            "fake-user",
            "Done",
            true,
            "2026-11-11T09:00:00.000+0000",
        ),
        (
            "PAY-3",
            "sam",
            "To Do",
            false,
            "2026-11-09T09:00:00.000+0000",
        ),
        (
            "PAY-4",
            "fake-user",
            "To Do",
            false,
            "2026-11-12T09:00:00.000+0000",
        ),
    ];

    /// `a%20b+c` → `a b c`.
    fn decode(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < b.len() => {
                    let h = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
                    match u8::from_str_radix(h, 16) {
                        Ok(v) => {
                            out.push(v);
                            i += 2;
                        }
                        Err(_) => out.push(b'%'),
                    }
                }
                c => out.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn param(query: &str, name: &str) -> Option<String> {
        query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| decode(v))
    }

    fn user_json(u: &(&str, &str, &str, &str), cloud: bool) -> Value {
        if cloud {
            json!({"accountId": u.1, "displayName": u.2, "emailAddress": u.3})
        } else {
            json!({"name": u.0, "key": u.0, "displayName": u.2, "emailAddress": u.3})
        }
    }

    /// The search: `assignee = currentUser()` or `assignee = "<id>"`
    /// (the username on Server, the account id on Cloud), `statusCategory
    /// != Done` when asked, newest updated first.
    fn search(jql: &str, cloud: bool) -> Result<Value, String> {
        let rest = jql
            .strip_prefix("assignee = ")
            .ok_or_else(|| format!("fake: cannot read `{jql}`"))?;
        let who = if rest.starts_with("currentUser()") {
            "fake-user".to_string()
        } else {
            let r = rest.strip_prefix('"').ok_or("fake: unquoted assignee")?;
            let id = &r[..r.find('"').ok_or("fake: unterminated")?];
            match USERS
                .iter()
                .find(|u| if cloud { u.1 == id } else { u.0 == id })
            {
                Some(u) => u.0.to_string(),
                None if cloud => String::new(),
                None => {
                    return Err(format!(
                        "The value '{id}' does not exist for the field 'assignee'."
                    ));
                }
            }
        };
        let open = jql.contains("statusCategory != Done");
        let mut rows: Vec<_> = ISSUES
            .iter()
            .filter(|i| i.1 == who && !(open && i.3))
            .collect();
        rows.sort_by(|a, b| b.4.cmp(a.4));
        let issues: Vec<Value> = rows
            .iter()
            .map(|i| {
                let u = USERS.iter().find(|u| u.0 == i.1).unwrap();
                json!({
                    "key": i.0,
                    "fields": {
                        "summary": format!("Issue {} from the fake Jira", i.0),
                        "status": {"name": i.2},
                        "issuetype": {"name": "Story"},
                        "assignee": user_json(u, cloud),
                        "updated": i.4
                    }
                })
            })
            .collect();
        Ok(json!({"issues": issues}))
    }

    fn reply(conn: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
        write!(
            conn,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
        conn.flush()
    }

    fn serve(mut conn: TcpStream, tokens: &AtomicUsize, cloud: bool) -> anyhow::Result<()> {
        let mut rd = BufReader::new(conn.try_clone()?);
        let mut line = String::new();
        rd.read_line(&mut line)?;
        let full = line.split_whitespace().nth(1).unwrap_or("/").to_string();
        let (path, query) = full.split_once('?').unwrap_or((&full, ""));
        let (path, query) = (path.to_string(), query.to_string());
        let mut len = 0usize;
        let mut auth = String::new();
        loop {
            let mut h = String::new();
            if rd.read_line(&mut h)? == 0 || h.trim().is_empty() {
                break;
            }
            let lower = h.to_ascii_lowercase();
            if let Some(v) = lower.strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
            if let Some(v) = h
                .split_once(':')
                .filter(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            {
                auth = v.1.trim().to_string();
            }
        }
        let mut body = vec![0u8; len];
        rd.read_exact(&mut body)?;
        let body = String::from_utf8_lossy(&body).to_string();
        match path.as_str() {
            "/oauth2/token" => {
                if body.contains("grant_type=client_credentials")
                    && body.contains("client_id=fake-id")
                {
                    tokens.fetch_add(1, Ordering::SeqCst);
                    reply(
                        &mut conn,
                        "200 OK",
                        &json!({"access_token": "fake-token", "expires_in": 3600, "token_type": "Bearer"}).to_string(),
                    )?;
                } else {
                    reply(
                        &mut conn,
                        "401 Unauthorized",
                        &json!({"error": "invalid_client", "error_description": "unknown client"})
                            .to_string(),
                    )?;
                }
            }
            "/story" => {
                if auth != "Bearer fake-token" {
                    reply(&mut conn, "401 Unauthorized", r#"{"message": "no token"}"#)?;
                } else {
                    let req: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    let key = req["key"]
                        .as_str()
                        .or_else(|| req["issueKey"].as_str())
                        .unwrap_or("")
                        .to_string();
                    if key.is_empty() {
                        reply(
                            &mut conn,
                            "400 Bad Request",
                            r#"{"message": "no key in the body"}"#,
                        )?;
                    } else {
                        let doc = json!({
                            "key": key,
                            "fields": {
                                "summary": format!("Story {key} from the fake API"),
                                "description": "h1. Goal\nDo the thing.\n* one\n* two",
                                "status": {"name": "To Do"},
                                "issuetype": {"name": "Story"}
                            }
                        });
                        reply(&mut conn, "200 OK", &doc.to_string())?;
                    }
                }
            }
            "/tokens" => {
                reply(
                    &mut conn,
                    "200 OK",
                    &json!({"tokens": tokens.load(Ordering::SeqCst)}).to_string(),
                )?;
            }
            // Jira: basic `fake-user` / `fake-jira-token`, or the PAT.
            p if p.starts_with("/rest/api/2/") => {
                let ok = auth == "Basic ZmFrZS11c2VyOmZha2UtamlyYS10b2tlbg=="
                    || auth == "Bearer fake-pat";
                if !ok {
                    reply(
                        &mut conn,
                        "401 Unauthorized",
                        r#"{"errorMessages": ["Unauthorized"]}"#,
                    )?;
                } else if p == "/rest/api/2/myself" {
                    reply(
                        &mut conn,
                        "200 OK",
                        &json!({"displayName": "Fake User", "name": "fake-user", "emailAddress": "fake-user@example.com"}).to_string(),
                    )?;
                } else if p == "/rest/api/2/serverInfo" {
                    let kind = if cloud { "Cloud" } else { "Server" };
                    reply(
                        &mut conn,
                        "200 OK",
                        &json!({"deploymentType": kind, "version": "9.12.0"}).to_string(),
                    )?;
                } else if p == "/rest/api/2/user/search" {
                    let q = param(&query, if cloud { "query" } else { "username" })
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let found: Vec<Value> = USERS
                        .iter()
                        .filter(|u| {
                            !q.is_empty()
                                && [u.0, u.2, u.3]
                                    .iter()
                                    .any(|f| f.to_ascii_lowercase().contains(&q))
                        })
                        .map(|u| user_json(u, cloud))
                        .collect();
                    reply(&mut conn, "200 OK", &Value::Array(found).to_string())?;
                } else if p == "/rest/api/2/search" && cloud {
                    reply(
                        &mut conn,
                        "410 Gone",
                        r#"{"errorMessages": ["use /rest/api/2/search/jql"]}"#,
                    )?;
                } else if p == "/rest/api/2/search" || (p == "/rest/api/2/search/jql" && cloud) {
                    match search(&param(&query, "jql").unwrap_or_default(), cloud) {
                        Ok(v) => reply(&mut conn, "200 OK", &v.to_string())?,
                        Err(m) => reply(
                            &mut conn,
                            "400 Bad Request",
                            &json!({"errorMessages": [m]}).to_string(),
                        )?,
                    }
                } else if let Some(key) = p.strip_prefix("/rest/api/2/issue/") {
                    if key.starts_with("NOPE-") {
                        reply(
                            &mut conn,
                            "404 Not Found",
                            r#"{"errorMessages": ["Issue does not exist or you do not have permission to see it."]}"#,
                        )?;
                        return Ok(());
                    }
                    let doc = json!({
                        "key": key,
                        "fields": {
                            "summary": format!("Story {key} from the fake Jira"),
                            "description": "h1. Goal\nDo the thing.",
                            "status": {"name": "In Progress"},
                            "issuetype": {"name": "Bug"},
                            "assignee": {"displayName": "Fake User", "name": "fake-user"},
                            "updated": "2026-11-10T09:00:00.000+0000"
                        }
                    });
                    reply(&mut conn, "200 OK", &doc.to_string())?;
                } else {
                    reply(&mut conn, "404 Not Found", "{}")?;
                }
            }
            _ => reply(&mut conn, "404 Not Found", "{}")?,
        }
        Ok(())
    }
}
