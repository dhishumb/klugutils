//! Stand-ins for tests: `issei fake listen <port>`, `fake exit <code>`,
//! `fake hang` play apps; `fake acp` plays an ACP coding agent. Hidden
//! from `--help`.

use std::{net::TcpListener, thread, time::Duration};

use clap::Subcommand;

#[derive(Subcommand, Debug)]
pub enum Fake {
    /// Open a TCP port (after an optional delay) and serve forever.
    Listen {
        port: u16,
        #[arg(long, default_value_t = 0)]
        after: u64,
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
}

pub fn run(cmd: Fake) -> anyhow::Result<()> {
    match cmd {
        Fake::Listen { port, after } => {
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
