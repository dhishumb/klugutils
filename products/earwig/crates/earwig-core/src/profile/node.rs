//! Node.js adapter: a CPU profile and JS heap usage over the inspector
//! protocol, mapped into the same [`ProfileSample`] and [`JsHeap`] types
//! as native sampling.
//!
//! The target needs its inspector open: started with `--inspect` (port
//! 9229 by default), or under `earwig run --node-inspect`, which sets
//! `NODE_OPTIONS=--inspect=127.0.0.1:0` so every node process picks a free
//! port and prints it (`Debugger listening on ws://...`). earwig finds the
//! inspector from the command line and those lines, and connects only to
//! ports the target process itself listens on.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::tree::{prune, rollup};
use super::ws::WsClient;
use crate::model::{CallNode, JsHeap, Millis, ProcessInfo, ProfileSample, ProfileSource, now_ms};
use crate::platform::{self, ToolGuard};

/// A Node process's inspector endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inspector {
    pub pid: u32,
    pub port: u16,
    pub ws_url: String,
    /// Script name the inspector reports.
    pub title: String,
}

/// Whether a process is Node.
pub fn is_node(p: &ProcessInfo) -> bool {
    let name = p.name.to_ascii_lowercase();
    let exe = p
        .path
        .as_deref()
        .and_then(|x| x.rsplit('/').next())
        .unwrap_or("")
        .to_ascii_lowercase();
    name == "node" || name == "nodejs" || exe == "node" || exe == "nodejs"
}

/// Inspector ports named on a command line or in `NODE_OPTIONS`-style
/// text: `--inspect`, `--inspect=9230`, `--inspect-brk=127.0.0.1:9230`.
/// `--inspect` without a port means 9229; port 0 (random) is skipped.
pub fn ports_from_args(command: &str) -> Vec<u16> {
    let mut out = Vec::new();
    for tok in command.split_whitespace() {
        let Some(rest) = tok
            .strip_prefix("--inspect-brk")
            .or_else(|| tok.strip_prefix("--inspect-wait"))
            .or_else(|| tok.strip_prefix("--inspect"))
        else {
            continue;
        };
        if rest.starts_with("-port") || rest.starts_with("-publish") {
            if let Some(p) = rest.split('=').nth(1).and_then(|p| p.parse().ok()) {
                out.push(p);
            }
            continue;
        }
        let port = match rest.strip_prefix('=') {
            None if rest.is_empty() => Some(9229),
            None => None,
            Some(v) => v.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()),
        };
        if let Some(p) = port.filter(|p| *p != 0) {
            out.push(p);
        }
    }
    out
}

/// The command line turns the inspector on (`--inspect`, `--inspect=…`,
/// `--inspect-brk`, `--inspect-wait`), whatever port it names.
pub fn has_inspect_flag(command: &str) -> bool {
    command.split_whitespace().any(|t| {
        ["--inspect", "--inspect-brk", "--inspect-wait"]
            .iter()
            .any(|f| t == *f || t.strip_prefix(f).is_some_and(|r| r.starts_with('=')))
    })
}

/// Ports from `Debugger listening on ws://127.0.0.1:PORT/uuid` lines.
pub fn ports_from_log(lines: &[String]) -> Vec<u16> {
    lines
        .iter()
        .filter_map(|l| {
            let i = l.find("Debugger listening on ws://")?;
            let rest = &l[i + "Debugger listening on ws://".len()..];
            let host = rest.split('/').next()?;
            host.rsplit(':').next()?.parse().ok()
        })
        .collect()
}

fn http_get(port: u16, path: &str, timeout: Duration) -> Option<String> {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut s = TcpStream::connect_timeout(&addr, timeout).ok()?;
    s.set_read_timeout(Some(timeout)).ok()?;
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes())
        .ok()?;
    let mut buf = Vec::new();
    let _ = s.take(1 << 20).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = text.split_once("\r\n\r\n")?;
    head.starts_with("HTTP/1.").then(|| body.to_string())
}

/// Ask a port for its inspector targets (`GET /json/list`).
pub fn probe(port: u16) -> Option<(String, String)> {
    let body = http_get(port, "/json/list", Duration::from_millis(800))?;
    let v: Value = serde_json::from_str(&body).ok()?;
    let t = v
        .as_array()?
        .iter()
        .find(|t| t.get("webSocketDebuggerUrl").is_some())?;
    Some((
        t["webSocketDebuggerUrl"].as_str()?.to_string(),
        t.get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    ))
}

/// Find the inspector of `pid` or one of its node descendants (the
/// deepest first: under `npm start` the app, not npm). `hint_ports` come
/// from logs; ports on command lines are added here. Only ports the
/// process itself listens on are contacted.
pub fn find_inspector(pid: u32, hint_ports: &[u16]) -> Option<Inspector> {
    let mut pids = platform::descendants(pid);
    pids.reverse();
    pids.push(pid);
    let listening = platform::listen_sockets().unwrap_or_default();
    for p in pids {
        let Some(info) = platform::process_info(p) else {
            continue;
        };
        if !is_node(&info) {
            continue;
        }
        let mut wanted = ports_from_args(&info.command);
        wanted.extend_from_slice(hint_ports);
        let own: Vec<u16> = listening
            .iter()
            .filter(|l| l.pid == p && (l.addr.is_loopback() || l.addr.is_unspecified()))
            .map(|l| l.port)
            .collect();
        let mut candidates: Vec<u16> = wanted.into_iter().filter(|w| own.contains(w)).collect();
        // Inspector on but its port unknown (`--inspect=127.0.0.1:0`, no
        // log seen): try the process's other loopback ports. This sends
        // one `GET /json/list` to each, so only when the flag is there.
        if has_inspect_flag(&info.command) {
            let loopback = listening
                .iter()
                .filter(|l| l.pid == p && l.addr.is_loopback())
                .map(|l| l.port);
            for port in loopback {
                if !candidates.contains(&port) {
                    candidates.push(port);
                }
            }
        }
        for port in candidates {
            if let Some((ws_url, title)) = probe(port) {
                return Some(Inspector {
                    pid: p,
                    port,
                    ws_url,
                    title,
                });
            }
        }
    }
    None
}

/// One inspector protocol session.
struct Cdp {
    ws: WsClient,
    next: u64,
}

impl Cdp {
    fn open(insp: &Inspector) -> Result<Cdp, String> {
        Ok(Cdp {
            ws: WsClient::connect(&insp.ws_url, Duration::from_secs(5))?,
            next: 1,
        })
    }

    /// Send a command and wait for its result (events in between are
    /// skipped).
    fn call(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        guard: &ToolGuard,
    ) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        self.ws
            .send_text(&json!({ "id": id, "method": method, "params": params }).to_string())?;
        let deadline = Instant::now() + timeout;
        loop {
            let msg = self.ws.recv_text(deadline, &|| guard.is_cancelled())?;
            let Ok(v) = serde_json::from_str::<Value>(&msg) else {
                continue;
            };
            if v.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(e) = v.get("error") {
                return Err(format!(
                    "{method}: {}",
                    e.get("message").and_then(Value::as_str).unwrap_or("error")
                ));
            }
            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

/// Record a CPU profile for `duration`, sampling every `interval_us`, and
/// return V8's `.cpuprofile` JSON as is (Chrome DevTools and speedscope
/// open it). Cancelling `guard` stops the profiler in the target and
/// returns an error.
pub fn cpu_profile_raw(
    insp: &Inspector,
    duration: Duration,
    interval_us: u64,
    guard: &ToolGuard,
) -> Result<Value, String> {
    let mut cdp = Cdp::open(insp)?;
    let t = Duration::from_secs(10);
    cdp.call("Profiler.enable", json!({}), t, guard)?;
    cdp.call(
        "Profiler.setSamplingInterval",
        json!({ "interval": interval_us.max(50) }),
        t,
        guard,
    )?;
    cdp.call("Profiler.start", json!({}), t, guard)?;
    let end = Instant::now() + duration;
    while Instant::now() < end && !guard.is_cancelled() {
        std::thread::sleep(Duration::from_millis(50));
    }
    // Always stop the profiler in the target, even when cancelled.
    let never = ToolGuard::new();
    let result = cdp.call("Profiler.stop", json!({}), Duration::from_secs(60), &never);
    let _ = cdp.call("Profiler.disable", json!({}), t, &never);
    cdp.ws.close();
    if guard.is_cancelled() {
        return Err("cancelled".into());
    }
    let mut r = result?;
    Ok(r["profile"].take())
}

/// Record a CPU profile (see [`cpu_profile_raw`]) as a [`ProfileSample`].
pub fn cpu_profile(
    insp: &Inspector,
    duration: Duration,
    interval_us: u64,
    guard: &ToolGuard,
) -> Result<ProfileSample, String> {
    let ts = now_ms();
    let raw = cpu_profile_raw(insp, duration, interval_us, guard)?;
    let mut p = profile_from_cpuprofile(&raw, insp.pid, ts)?;
    if !insp.title.is_empty() {
        p.process = Some(format!("node {}", insp.title));
    }
    Ok(p)
}

/// JS heap usage (`Runtime.getHeapUsage`).
pub fn js_heap(insp: &Inspector, guard: &ToolGuard) -> Result<JsHeap, String> {
    let mut cdp = Cdp::open(insp)?;
    let r = cdp.call(
        "Runtime.getHeapUsage",
        json!({}),
        Duration::from_secs(10),
        guard,
    );
    cdp.ws.close();
    let r = r?;
    Ok(JsHeap {
        used_bytes: r.get("usedSize").and_then(Value::as_f64).unwrap_or(0.0) as u64,
        total_bytes: r.get("totalSize").and_then(Value::as_f64).unwrap_or(0.0) as u64,
    })
}

/// `file:///a/b/app.js` → `app.js`; built-ins keep their scheme name.
fn script_name(url: &str) -> String {
    if url.is_empty() {
        return "(V8)".into();
    }
    let path = url.strip_prefix("file://").unwrap_or(url);
    path.rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

/// Map a V8 `.cpuprofile` (the `profile` of `Profiler.stop`) to a
/// [`ProfileSample`]: one thread ("JavaScript"), modules are scripts.
pub fn profile_from_cpuprofile(
    v: &Value,
    pid: u32,
    ts_ms: Millis,
) -> Result<ProfileSample, String> {
    let nodes = v
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or("the CPU profile has no nodes")?;
    let mut by_id = std::collections::HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        if let Some(id) = n.get("id").and_then(Value::as_u64) {
            by_id.insert(id, i);
        }
    }
    if nodes.is_empty() {
        return Err("the CPU profile has no nodes".into());
    }
    let root_idx = nodes
        .iter()
        .position(|n| n["callFrame"]["functionName"].as_str() == Some("(root)"))
        .unwrap_or(0);
    fn build(
        nodes: &[Value],
        by_id: &std::collections::HashMap<u64, usize>,
        i: usize,
        depth: usize,
    ) -> CallNode {
        let n = &nodes[i];
        let cf = &n["callFrame"];
        let url = cf["url"].as_str().unwrap_or("");
        let mut function = cf["functionName"].as_str().unwrap_or("").to_string();
        if function.is_empty() {
            function = "(anonymous)".into();
        }
        let line = cf["lineNumber"].as_i64().unwrap_or(-1);
        let module = script_name(url);
        let mut c = CallNode::leaf(&module, &function, 0);
        c.self_samples = n["hitCount"].as_u64().unwrap_or(0);
        if line >= 0 && !url.is_empty() {
            c.source = Some(format!("{module}:{}", line + 1));
        }
        c.waiting = function == "(idle)";
        if depth < 512 {
            for id in n["children"].as_array().into_iter().flatten() {
                if let Some(&ci) = id.as_u64().and_then(|id| by_id.get(&id)) {
                    c.children.push(build(nodes, by_id, ci, depth + 1));
                }
            }
        }
        c.samples = c.self_samples + c.children.iter().map(|k| k.samples).sum::<u64>();
        c.children.sort_by_key(|a| std::cmp::Reverse(a.samples));
        c
    }
    let js_root = build(nodes, &by_id, root_idx, 0);
    let mut thread = CallNode::leaf("", "JavaScript (main thread)", js_root.samples);
    thread.thread = true;
    thread.self_samples = js_root.self_samples;
    thread.children = js_root.children;
    let mut root = CallNode::leaf("", "all threads", thread.samples);
    root.self_samples = 0;
    root.children = vec![thread];

    let samples = v["samples"].as_array().map(Vec::len).unwrap_or(0) as u64;
    let start = v["startTime"].as_f64().unwrap_or(0.0);
    let end = v["endTime"].as_f64().unwrap_or(start);
    let span_us = (end - start).max(0.0) as u64;
    let count = root.samples.max(samples);
    let interval_us = span_us.checked_div(count).unwrap_or(1).max(1);
    let r = rollup(&root, interval_us);
    prune(&mut root, r.sample_count / 2000, 4000);
    let mut warnings = Vec::new();
    if count == 0 {
        warnings.push("the CPU profile has no samples".into());
    }
    Ok(ProfileSample {
        pid,
        ts_ms,
        duration_ms: span_us / 1000,
        interval_us,
        sample_count: r.sample_count,
        functions: r.functions,
        call_tree: Some(root),
        id: 0,
        source: ProfileSource::NodeInspector,
        process: None,
        threads: 1,
        waiting_samples: r.waiting_samples,
        missing_symbol_samples: 0,
        modules: r.modules,
        images: r.images,
        warnings,
        partial: false,
        timelines: Vec::new(),
        timelines_shed: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_ports_from_args_and_logs() {
        assert_eq!(ports_from_args("node --inspect app.js"), vec![9229]);
        assert_eq!(ports_from_args("node --inspect=9333 app.js"), vec![9333]);
        assert_eq!(
            ports_from_args("node --inspect-brk=127.0.0.1:9444 app.js"),
            vec![9444]
        );
        assert_eq!(
            ports_from_args("node --inspect-port=9555 app.js"),
            vec![9555]
        );
        assert!(ports_from_args("node --inspect=127.0.0.1:0 app.js").is_empty());
        assert!(ports_from_args("node app.js --inspector-ui").is_empty());
        assert!(has_inspect_flag("node --inspect=127.0.0.1:0 app.js"));
        assert!(has_inspect_flag("node --inspect app.js"));
        assert!(has_inspect_flag("node --inspect-brk=9229 app.js"));
        assert!(!has_inspect_flag("node app.js --inspector-ui"));
        assert!(!has_inspect_flag("node --inspect-port=9229 app.js"));
        let lines = vec![
            "Debugger listening on ws://127.0.0.1:50573/9b2c5109-afa5-4219-a249-074384f712b7"
                .to_string(),
            "For help, see: https://nodejs.org/en/docs/inspector".to_string(),
        ];
        assert_eq!(ports_from_log(&lines), vec![50573]);
        let p = ProcessInfo {
            pid: 1,
            name: "node".into(),
            command: String::new(),
            path: Some("/Users/x/.nvm/versions/node/v24/bin/node".into()),
        };
        assert!(is_node(&p));
        assert!(!is_node(&ProcessInfo {
            name: "nodemon".into(),
            path: None,
            ..p
        }));
    }

    #[test]
    fn maps_a_real_cpu_profile() {
        let v: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/profile/node_cpuprofile.json"
        ))
        .unwrap();
        let p = profile_from_cpuprofile(&v, 7, 1).unwrap();
        assert_eq!(p.source, ProfileSource::NodeInspector);
        assert_eq!(p.threads, 1);
        assert!(p.sample_count > 100, "{}", p.sample_count);
        let slow = p
            .functions
            .iter()
            .find(|f| f.function == "slowChecksum")
            .unwrap();
        assert_eq!(slow.module, "slow.js");
        assert!(slow.source.as_deref().unwrap().starts_with("slow.js:"));
        // Most of the busy time is in slowChecksum.
        assert!(
            slow.total_samples * 2 > p.busy_samples(),
            "{} of {}",
            slow.total_samples,
            p.busy_samples()
        );
        let top_busy = p
            .functions
            .iter()
            .find(|f| !f.waiting && f.function != "(program)")
            .unwrap();
        assert_eq!(top_busy.function, "slowChecksum");
        assert!(p.modules.iter().any(|m| m.name == "slow.js"));
    }

    #[test]
    fn malformed_profiles_are_errors_not_panics() {
        assert!(profile_from_cpuprofile(&json!({}), 1, 0).is_err());
        assert!(profile_from_cpuprofile(&json!({"nodes": []}), 1, 0).is_err());
        let p = profile_from_cpuprofile(&json!({"nodes": [{"id": 1}]}), 1, 0).unwrap();
        assert_eq!(p.sample_count, 0);
        let p = profile_from_cpuprofile(
            &json!({"nodes": [{"id": 1, "callFrame": {"functionName": "(root)"}, "children": [2, 99]},
                              {"id": 2, "callFrame": {"functionName": "", "url": "file:///a/x.js", "lineNumber": 3}, "hitCount": 5, "children": [1]}],
                    "startTime": 0, "endTime": 5000, "samples": [2,2,2,2,2]}),
            1,
            0,
        )
        .unwrap();
        // A cycle back to the root is cut by the depth limit, not a hang.
        assert!(p.sample_count >= 5);
        assert!(
            p.functions
                .iter()
                .any(|f| f.function == "(anonymous)" && f.source.as_deref() == Some("x.js:4"))
        );
    }
}
