//! Node.js adapter: a CPU profile and JS heap usage over the inspector
//! protocol, mapped into the same [`ProfileSample`] and [`JsHeap`] types
//! as native sampling.
//!
//! The target needs its inspector open: started with `--inspect` (port
//! 9229 by default), or under `earwig run --node-inspect`, which sets
//! `NODE_OPTIONS=--inspect=127.0.0.1:0` so every node process picks a free
//! port and prints it (`Debugger listening on ws://...`). earwig finds the
//! inspector from the command line and those lines, and connects only to
//! ports the target process itself listens on. earwig never opens an
//! inspector in a running process (no `SIGUSR1`): one that is closed
//! stays closed, and the window says how to open it.
//!
//! **Each sample's time.** V8's profile gives every sample's time
//! (`startTime` plus `timeDeltas`, microseconds) on V8's own clock, not
//! the wall clock. [`match_clock`] places that clock on earwig's: V8
//! reads `startTime` while it handles `Profiler.start` and `endTime`
//! while it handles `Profiler.stop`, so each lies between earwig sending
//! the command and the reply arriving, on earwig's clock. The two
//! brackets give the offset to within half their overlap (a loopback
//! round trip, usually under a millisecond); when they disagree (the
//! computer slept, the clock was set, the inspector answered slowly) the
//! window keeps its totals and says why it has no times
//! ([`ProfileSample::untimed_reason`]), rather than guess.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::timeline::MAX_TIMELINE_SAMPLES;
use super::tree::{prune, rollup};
use super::ws::WsClient;
use crate::model::{
    CallNode, CodeOrigin, JsHeap, Millis, ProcessInfo, ProfileSample, ProfileSource,
    SampleTimeline, TimedFrame, TimedStack,
};
use crate::platform::{self, ToolGuard};

/// The most a window's sample times may be off earwig's clock: past
/// this, the window keeps its totals but no per-sample times.
pub const MAX_CLOCK_ERROR_US: u64 = 10_000;
/// How fast V8's clock and earwig's may drift apart (parts per million)
/// before a window's times are not trusted: NTP slews a clock by at most
/// 500 ppm, so more means a jump (sleep, the clock set by hand).
pub const MAX_DRIFT_PPM: u64 = 1000;
/// The JavaScript thread's name in call trees and timelines.
pub const JS_THREAD: &str = "JavaScript (main thread)";

/// A Node process's inspector endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inspector {
    pub pid: u32,
    pub port: u16,
    pub ws_url: String,
    /// Script name the inspector reports.
    pub title: String,
}

/// Whether `pid` or a process under it is Node.
pub fn has_node(pid: u32) -> bool {
    let mut pids = platform::descendants(pid);
    pids.push(pid);
    pids.into_iter()
        .filter_map(platform::process_info)
        .any(|p| is_node(&p))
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

/// earwig's own connections to inspectors, as (earwig's end, the
/// inspector's end). earwig's interposer in a node process sees them
/// arrive like any request to node; they are earwig's, not the app's, so
/// their flows are left out ([`is_own_connection`]). At most
/// [`MAX_OWN_CONNECTIONS`]; one unused for a day goes.
static OWN: std::sync::OnceLock<std::sync::Mutex<crate::aging::AgedSet<(SocketAddr, SocketAddr)>>> =
    std::sync::OnceLock::new();

/// How many of earwig's inspector connections are remembered: a few per
/// window and process; one an hour old is long finished.
pub const MAX_OWN_CONNECTIONS: usize = 256;

fn own() -> std::sync::MutexGuard<'static, crate::aging::AgedSet<(SocketAddr, SocketAddr)>> {
    OWN.get_or_init(|| std::sync::Mutex::new(crate::aging::AgedSet::new(MAX_OWN_CONNECTIONS)))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn note_own(
    set: &mut crate::aging::AgedSet<(SocketAddr, SocketAddr)>,
    s: &TcpStream,
    now: crate::model::Millis,
) {
    if let (Ok(ours), Ok(theirs)) = (s.local_addr(), s.peer_addr()) {
        set.tick(now);
        set.insert((ours, theirs), (), now);
    }
}

/// Remember `s` as earwig's own, before anything is written on it (so
/// before the interposer can report it).
pub(crate) fn mark_own(s: &TcpStream) {
    note_own(&mut own(), s, crate::model::now_ms());
}

/// Whether a connection that arrived at `local` from `remote` is one
/// earwig made to an inspector.
pub(crate) fn is_own_connection(local: SocketAddr, remote: SocketAddr) -> bool {
    own().contains(&(remote, local), crate::model::now_ms())
}

fn http_get(port: u16, path: &str, timeout: Duration) -> Option<String> {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut s = TcpStream::connect_timeout(&addr, timeout).ok()?;
    mark_own(&s);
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
    pids.into_iter()
        .find_map(|p| inspector_of(p, hint_ports, &listening, &[]))
}

/// The inspector of `p`, when it is node and one of the ports it listens
/// on answers as one. `known` inspectors still listening are taken as
/// they are, without asking the port again.
fn inspector_of(
    p: u32,
    hint_ports: &[u16],
    listening: &[platform::ListenSocket],
    known: &[Inspector],
) -> Option<Inspector> {
    let info = platform::process_info(p)?;
    if !is_node(&info) {
        return None;
    }
    let own: Vec<u16> = listening
        .iter()
        .filter(|l| l.pid == p && (l.addr.is_loopback() || l.addr.is_unspecified()))
        .map(|l| l.port)
        .collect();
    if let Some(k) = known.iter().find(|k| k.pid == p && own.contains(&k.port)) {
        return Some(k.clone());
    }
    let mut wanted = ports_from_args(&info.command);
    wanted.extend_from_slice(hint_ports);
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
    candidates.into_iter().find_map(|port| {
        probe(port).map(|(ws_url, title)| Inspector {
            pid: p,
            port,
            ws_url,
            title,
        })
    })
}

/// Every node process under `pid` (and `pid` itself) whose inspector is
/// reachable, except one that only started another of them (`npm start`
/// starting the app, both with `NODE_OPTIONS=--inspect`): the app, not
/// npm. `known` are inspectors found before (reused while their process
/// still listens on the port, so a port is asked once).
pub fn find_inspectors(pid: u32, hint_ports: &[u16], known: &[Inspector]) -> Vec<Inspector> {
    let mut pids = platform::descendants(pid);
    pids.push(pid);
    let listening = platform::listen_sockets().unwrap_or_default();
    let found: Vec<Inspector> = pids
        .into_iter()
        .filter_map(|p| inspector_of(p, hint_ports, &listening, known))
        .collect();
    if found.len() < 2 {
        return found;
    }
    let pids: Vec<u32> = found.iter().map(|i| i.pid).collect();
    found
        .iter()
        .filter(|i| {
            !platform::descendants(i.pid)
                .iter()
                .any(|d| *d != i.pid && pids.contains(d))
        })
        .cloned()
        .collect()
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
        self.call_timed(method, params, timeout, guard)
            .map(|(v, _)| v)
    }

    /// [`Cdp::call`], with when the command was sent and when its answer
    /// arrived (before it is parsed: a profile takes a while), on
    /// earwig's clock and on the monotonic one.
    fn call_timed(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        guard: &ToolGuard,
    ) -> Result<(Value, Stamps), String> {
        let id = self.next;
        self.next += 1;
        let text = json!({ "id": id, "method": method, "params": params }).to_string();
        let sent_at = Instant::now();
        let sent = wall_us();
        self.ws.send_text(&text)?;
        let deadline = Instant::now() + timeout;
        loop {
            let msg = self.ws.recv_text(deadline, &|| guard.is_cancelled())?;
            let answered = wall_us();
            let answered_at = Instant::now();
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
            let mut v = v;
            let stamps = Stamps {
                sent_us: sent,
                answered_us: answered,
                sent_at,
                answered_at,
            };
            return Ok((v["result"].take(), stamps));
        }
    }
}

/// When a command was sent and its answer came: wall-clock µs, and the
/// monotonic clock (`Instant`), which counts like V8's (unslewed).
#[derive(Clone, Copy, Debug)]
struct Stamps {
    sent_us: u64,
    answered_us: u64,
    sent_at: Instant,
    answered_at: Instant,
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
    record(insp, duration, interval_us, guard).map(|(v, _)| v)
}

/// Microseconds since the epoch, on earwig's clock.
fn wall_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

/// [`cpu_profile_raw`], and when earwig asked V8 to start and stop and
/// when the answers came, on earwig's clock (see [`match_clock`]).
fn record(
    insp: &Inspector,
    duration: Duration,
    interval_us: u64,
    guard: &ToolGuard,
) -> Result<(Value, Brackets), String> {
    let mut cdp = Cdp::open(insp)?;
    let t = Duration::from_secs(10);
    cdp.call("Profiler.enable", json!({}), t, guard)?;
    cdp.call(
        "Profiler.setSamplingInterval",
        json!({ "interval": interval_us.max(50) }),
        t,
        guard,
    )?;
    let (_, started) = cdp.call_timed("Profiler.start", json!({}), t, guard)?;
    let end = Instant::now() + duration;
    while Instant::now() < end && !guard.is_cancelled() {
        std::thread::sleep(Duration::from_millis(50));
    }
    // Always stop the profiler in the target, even when cancelled.
    let never = ToolGuard::new();
    let result = cdp.call_timed("Profiler.stop", json!({}), Duration::from_secs(60), &never);
    let _ = cdp.call("Profiler.disable", json!({}), t, &never);
    cdp.ws.close();
    if guard.is_cancelled() {
        return Err("cancelled".into());
    }
    let (mut r, stopped) = result?;
    // How far the wall clock moved apart from the monotonic one over the
    // window (an NTP slew): the brackets alone cannot see it.
    let wall = stopped.answered_us.saturating_sub(started.sent_us) as i128;
    let mono = stopped
        .answered_at
        .saturating_duration_since(started.sent_at)
        .as_micros() as i128;
    let b = Brackets {
        start_sent_us: started.sent_us,
        start_answered_us: started.answered_us,
        stop_sent_us: stopped.sent_us,
        stop_answered_us: stopped.answered_us,
        slew_us: (wall - mono).unsigned_abs() as u64,
    };
    Ok((r["profile"].take(), b))
}

/// Record a CPU profile (see [`cpu_profile_raw`]) as a [`ProfileSample`],
/// with each sample's time ([`ProfileSample::timelines`]) when V8's clock
/// could be matched to earwig's, else the reason in
/// [`ProfileSample::untimed_reason`].
pub fn cpu_profile(
    insp: &Inspector,
    duration: Duration,
    interval_us: u64,
    guard: &ToolGuard,
) -> Result<ProfileSample, String> {
    let (raw, b) = record(insp, duration, interval_us, guard)?;
    let mut p = profile_from_cpuprofile(&raw, insp.pid, b.start_sent_us / 1000)?;
    let name = platform::process_info(insp.pid)
        .map(|i| i.name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "node".into());
    let label = format!("{name} (pid {})", insp.pid);
    p.process = Some(label.clone());
    let start = raw["startTime"].as_f64().unwrap_or(f64::NAN);
    let end = raw["endTime"].as_f64().unwrap_or(f64::NAN);
    match match_clock(start, end, &b) {
        Ok(m) => {
            if let Some(t) = timeline_from_cpuprofile(&raw, insp.pid, &label, &m) {
                if t.cut {
                    p.warnings.push(format!(
                        "pid {}: only the first {MAX_TIMELINE_SAMPLES} samples of this window \
                         keep their time (its bound); calls after that have no per-call profile",
                        insp.pid
                    ));
                }
                p.timelines.push(t);
            }
        }
        Err(why) => {
            p.warnings.push(why.clone());
            p.untimed_reason = Some(why);
        }
    }
    Ok(p)
}

/// When earwig sent `Profiler.start` and `Profiler.stop`, and when their
/// answers came: microseconds since the epoch, on earwig's clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Brackets {
    pub start_sent_us: u64,
    pub start_answered_us: u64,
    pub stop_sent_us: u64,
    pub stop_answered_us: u64,
    /// How much the wall clock gained or lost against the monotonic
    /// clock (V8's kind) from the first send to the last answer: a slew
    /// (NTP) the window's one offset does not follow.
    pub slew_us: u64,
}

/// V8's profile clock placed on earwig's ([`match_clock`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockMatch {
    /// The profile's `startTime` and `endTime` (V8's clock, µs).
    v8_start: f64,
    v8_end: f64,
    /// earwig's clock minus V8's, at `v8_start` and at `v8_end`.
    offset_start: f64,
    offset_end: f64,
    /// How far a placed time may be off, either way (µs).
    pub error_us: u64,
}

impl ClockMatch {
    /// A time on V8's clock on earwig's (µs since the epoch).
    pub fn wall_us(&self, v8_us: f64) -> f64 {
        let span = self.v8_end - self.v8_start;
        let off = if span > 0.0 {
            let f = ((v8_us - self.v8_start) / span).clamp(0.0, 1.0);
            self.offset_start + (self.offset_end - self.offset_start) * f
        } else {
            self.offset_start
        };
        v8_us + off
    }
}

/// Place V8's profile clock on earwig's. V8 reads the profile's
/// `startTime` (`v8_start`) while it handles `Profiler.start`, and
/// `endTime` (`v8_end`) while it handles `Profiler.stop`; each therefore
/// lies inside its bracket (sent to answered) on earwig's clock, and each
/// bracket bounds the offset between the clocks. When the two bounds
/// overlap, the offset is the middle of the overlap and the error half
/// its width, plus any slew of the wall clock earwig measured during the
/// window ([`Brackets::slew_us`]). The middle is the placement whose
/// error can be promised smallest: V8 in fact reads its clock early in
/// each bracket (it starts the sampler, or writes the profile, after),
/// so placements run late by up to that error, never past it. When they
/// do not (the clocks ran at slightly different
/// rates over the window), the offset runs from the middle of one
/// bracket to the middle of the other, and the error is the wider
/// bracket's half, so long as the clocks drifted less than
/// [`MAX_DRIFT_PPM`]. More drift, an error over [`MAX_CLOCK_ERROR_US`],
/// or times missing: an `Err` with the reason in plain words.
pub fn match_clock(v8_start: f64, v8_end: f64, b: &Brackets) -> Result<ClockMatch, String> {
    const NOT_PLACED: &str = "so this window's JavaScript samples are not placed on calls (the \
                              Whole program tab has its totals)";
    if !v8_start.is_finite() || !v8_end.is_finite() || v8_end < v8_start {
        return Err(format!(
            "Node's CPU profile came without its start and end times, {NOT_PLACED}"
        ));
    }
    let (s0, s1) = (b.start_sent_us as f64, b.start_answered_us as f64);
    let (e0, e1) = (b.stop_sent_us as f64, b.stop_answered_us as f64);
    if s1 < s0 || e1 < e0 || e0 < s1 {
        return Err(format!(
            "earwig's clock went backwards during the window, {NOT_PLACED}"
        ));
    }
    // The offset (earwig minus V8) lies in [s0 - start, s1 - start] by
    // the start, and in [e0 - end, e1 - end] by the stop.
    let (a_lo, a_hi) = (s0 - v8_start, s1 - v8_start);
    let (z_lo, z_hi) = (e0 - v8_end, e1 - v8_end);
    let (lo, hi) = (a_lo.max(z_lo), a_hi.min(z_hi));
    let m = if lo <= hi {
        let off = (lo + hi) / 2.0;
        ClockMatch {
            v8_start,
            v8_end,
            offset_start: off,
            offset_end: off,
            error_us: ((hi - lo) / 2.0).ceil() as u64 + b.slew_us,
        }
    } else {
        let gap = lo - hi;
        let allowed = (v8_end - v8_start) * MAX_DRIFT_PPM as f64 / 1e6;
        if gap > allowed {
            return Err(format!(
                "Node's clock and earwig's drifted {} apart over this window (the computer \
                 slept, or the clock was set), {NOT_PLACED}",
                crate::table::human_us(gap as u64)
            ));
        }
        ClockMatch {
            v8_start,
            v8_end,
            offset_start: (a_lo + a_hi) / 2.0,
            offset_end: (z_lo + z_hi) / 2.0,
            error_us: ((a_hi - a_lo).max(z_hi - z_lo) / 2.0).ceil() as u64,
        }
    };
    if m.error_us > MAX_CLOCK_ERROR_US {
        return Err(format!(
            "Node's inspector answered slowly (its clock could be matched to earwig's only to \
             within ±{}), {NOT_PLACED}",
            crate::table::human_us(m.error_us)
        ));
    }
    Ok(m)
}

/// Where a script's code comes from, from its URL: Node's own
/// (`node:fs`), a package (`…/node_modules/express/…`), V8 itself (no
/// URL), else the app's.
fn origin_of(url: &str) -> (CodeOrigin, String) {
    if url.is_empty() {
        return (CodeOrigin::Runtime, "runtime".into());
    }
    if url.starts_with("node:") {
        return (CodeOrigin::Stdlib, "node".into());
    }
    if let Some(i) = url.rfind("/node_modules/") {
        let rest = &url[i + "/node_modules/".len()..];
        let mut parts = rest.split('/');
        let first = parts.next().unwrap_or("");
        let name = if first.starts_with('@') {
            format!("{first}/{}", parts.next().unwrap_or(""))
        } else {
            first.to_string()
        };
        return (CodeOrigin::Library, name);
    }
    (CodeOrigin::App, "your code".into())
}

/// One V8 profile's samples with their times, placed on earwig's clock by
/// `m`: a [`SampleTimeline`] of one thread ([`JS_THREAD`]). At most
/// [`MAX_TIMELINE_SAMPLES`] samples (`cut` past that); a sample naming a
/// node the profile lacks is dropped. `None` when the profile has no
/// samples or no times.
pub fn timeline_from_cpuprofile(
    v: &Value,
    pid: u32,
    process: &str,
    m: &ClockMatch,
) -> Option<SampleTimeline> {
    let nodes = v.get("nodes")?.as_array()?;
    let samples = v.get("samples")?.as_array()?;
    let deltas = v.get("timeDeltas")?.as_array()?;
    let v8_start = v.get("startTime")?.as_f64()?;
    let v8_end = v.get("endTime")?.as_f64().unwrap_or(v8_start);
    if samples.is_empty() {
        return None;
    }
    let mut by_id: HashMap<u64, usize> = HashMap::with_capacity(nodes.len());
    let mut parent: HashMap<u64, u64> = HashMap::with_capacity(nodes.len());
    for (i, n) in nodes.iter().enumerate() {
        let Some(id) = n.get("id").and_then(Value::as_u64) else {
            continue;
        };
        by_id.insert(id, i);
        for c in n["children"].as_array().into_iter().flatten() {
            if let Some(c) = c.as_u64() {
                parent.entry(c).or_insert(id);
            }
        }
    }
    let start_us = m.wall_us(v8_start).round().max(0.0) as u64;
    let mut t = SampleTimeline {
        pid,
        process: process.to_string(),
        source: ProfileSource::NodeInspector,
        start_us,
        span_us: (m.wall_us(v8_end) - start_us as f64).max(0.0) as u64,
        clock_error_us: m.error_us,
        ..SampleTimeline::default()
    };
    let mut frame_ix: HashMap<(String, String, Option<String>), u32> = HashMap::new();
    let mut stack_of: HashMap<u64, Option<u32>> = HashMap::new();
    let mut at = v8_start;
    // The time between samples, from the gaps after the first sample
    // (the first waits for V8's sampler thread to start).
    let (mut gaps, mut n_gaps) = (0.0, 0u64);
    for (i, (s, d)) in samples.iter().zip(deltas).enumerate() {
        let d = d.as_f64().unwrap_or(0.0);
        at += d;
        if i > 0 && d > 0.0 {
            gaps += d;
            n_gaps += 1;
        }
        let Some(id) = s.as_u64() else {
            continue;
        };
        let st = match stack_of.get(&id) {
            Some(st) => *st,
            None => {
                let st = stack_for(id, nodes, &by_id, &parent, &mut t, &mut frame_ix);
                stack_of.insert(id, st);
                st
            }
        };
        let Some(st) = st else {
            continue;
        };
        if t.at_us.len() >= MAX_TIMELINE_SAMPLES {
            t.cut = true;
            break;
        }
        let off = (m.wall_us(at) - start_us as f64).max(0.0);
        let Ok(off) = u32::try_from(off as u64) else {
            t.cut = true;
            break;
        };
        t.at_us.push(off);
        t.stack.push(st);
    }
    if t.is_empty() {
        return None;
    }
    t.interval_us = ((gaps / n_gaps.max(1) as f64) as u64).max(1);
    Some(t)
}

/// The stack of profile node `id` (root first, the root itself left
/// out), added to `t` (frames shared by function, script and line).
fn stack_for(
    id: u64,
    nodes: &[Value],
    by_id: &HashMap<u64, usize>,
    parent: &HashMap<u64, u64>,
    t: &mut SampleTimeline,
    frame_ix: &mut HashMap<(String, String, Option<String>), u32>,
) -> Option<u32> {
    let mut chain = Vec::new();
    let mut at = Some(id);
    while let Some(i) = at {
        let n = &nodes[*by_id.get(&i)?];
        if n["callFrame"]["functionName"].as_str() == Some("(root)") || chain.len() > 4096 {
            break;
        }
        chain.push(n);
        at = parent.get(&i).copied();
    }
    chain.reverse();
    chain.truncate(400);
    let mut frames = Vec::with_capacity(chain.len());
    for n in chain {
        let cf = &n["callFrame"];
        let url = cf["url"].as_str().unwrap_or("");
        let mut function = cf["functionName"].as_str().unwrap_or("").to_string();
        if function.is_empty() {
            function = "(anonymous)".into();
        }
        let module = script_name(url);
        let line = cf["lineNumber"].as_i64().unwrap_or(-1);
        let source = (line >= 0 && !url.is_empty()).then(|| format!("{module}:{}", line + 1));
        let key = (function, module, source);
        let ix = match frame_ix.get(&key) {
            Some(ix) => *ix,
            None => {
                let (origin, namespace) = origin_of(url);
                t.frames.push(TimedFrame {
                    waiting: key.0 == "(idle)",
                    function: key.0.clone(),
                    module: key.1.clone(),
                    namespace: Some(namespace),
                    source: key.2.clone(),
                    origin: Some(origin),
                });
                let ix = (t.frames.len() - 1) as u32;
                frame_ix.insert(key, ix);
                ix
            }
        };
        frames.push(ix);
    }
    if frames.is_empty() {
        return None;
    }
    t.stacks.push(TimedStack {
        thread: JS_THREAD.into(),
        frames,
    });
    Some((t.stacks.len() - 1) as u32)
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

/// `file:///a/b/app.js` → `app.js`; built-ins keep their scheme name. A
/// query or fragment (`app.js?token=…`) is dropped: never in a frame.
fn script_name(url: &str) -> String {
    if url.is_empty() {
        return "(V8)".into();
    }
    let url = url.split(['?', '#']).next().unwrap_or(url);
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
    let mut thread = CallNode::leaf("", JS_THREAD, js_root.samples);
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
        untimed_reason: None,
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

    fn brackets(s0: u64, s1: u64, e0: u64, e1: u64) -> Brackets {
        Brackets {
            start_sent_us: s0,
            start_answered_us: s1,
            stop_sent_us: e0,
            stop_answered_us: e1,
            slew_us: 0,
        }
    }

    #[test]
    fn a_wall_clock_slewed_during_the_window_widens_the_error() {
        // The same overlapping brackets; the wall clock gained 150 µs on
        // the monotonic one meanwhile: the one offset may be that much
        // off at one end, and the error says so.
        let (s, e) = (0.0, 2_000_000.0);
        let mut b = brackets(1_000_000, 1_000_400, 3_000_100, 3_000_300);
        let still = match_clock(s, e, &b).unwrap();
        b.slew_us = 150;
        let slewed = match_clock(s, e, &b).unwrap();
        assert_eq!(slewed.error_us, still.error_us + 150);
        assert_eq!(slewed.wall_us(s), still.wall_us(s));
    }

    #[test]
    fn the_clock_is_matched_inside_both_brackets() {
        // V8 at 1000 s; earwig 5 s ahead. The start was seen 1.0 to 1.6
        // ms after sending, the stop 0.2 to 0.6 ms after: the offset is
        // in [5_000_000+200, 5_000_000+600] by the stop and
        // [5_000_000-600, 5_000_000+0] by the start... built so they
        // overlap on [+200, +400].
        let (s, e) = (1_000_000_000.0, 1_002_000_000.0);
        let off = 5_000_000.0;
        let b = brackets(
            (s + off - 400.0) as u64 + 600,
            (s + off + 400.0) as u64 + 600,
            (e + off - 200.0) as u64 + 400,
            (e + off + 200.0) as u64 + 400,
        );
        let m = match_clock(s, e, &b).unwrap();
        // Start says [+200, +1000], stop [+200, +600]: overlap [+200, +600].
        assert_eq!(m.error_us, 200);
        assert_eq!(m.wall_us(s), s + off + 400.0);
        assert_eq!(m.wall_us(e), e + off + 400.0);
        // A sample in the middle moves with the same offset.
        assert_eq!(m.wall_us(s + 1000.0), s + off + 1400.0);
    }

    #[test]
    fn clocks_that_drift_a_little_are_matched_from_end_to_end() {
        // 10 s window; the clocks drift 2 ms apart (200 ppm, NTP slew):
        // the brackets do not overlap, the offset runs from one to the
        // other.
        let (s, e) = (0.0, 10_000_000.0);
        let b = brackets(1_000_000, 1_000_200, 11_002_000, 11_002_400);
        let m = match_clock(s, e, &b).unwrap();
        assert_eq!(m.error_us, 200);
        assert_eq!(m.wall_us(s), 1_000_100.0);
        assert_eq!(m.wall_us(e), 11_002_200.0);
        assert_eq!(m.wall_us(5_000_000.0), 6_001_150.0);
        // Past the ends the offset stays the end's.
        assert_eq!(m.wall_us(e + 10.0), 11_002_210.0);
    }

    #[test]
    fn clocks_that_cannot_be_matched_say_why() {
        let (s, e) = (0.0, 2_000_000.0);
        // The computer slept a second during the window: V8's clock
        // stopped, earwig's did not.
        let slept = brackets(1_000_000, 1_000_300, 4_000_000, 4_000_500);
        let why = match_clock(s, e, &slept).unwrap_err();
        assert!(why.contains("drifted") && why.contains("slept"), "{why}");
        assert!(why.contains("not placed on calls"), "{why}");
        // The inspector answered in 40 ms both times: ±20 ms is too wide.
        let slow = brackets(1_000_000, 1_040_000, 3_000_000, 3_040_000);
        let why = match_clock(s, e, &slow).unwrap_err();
        assert!(
            why.contains("answered slowly") && why.contains("±20"),
            "{why}"
        );
        // No times in the profile.
        assert!(match_clock(f64::NAN, e, &slept).is_err());
        assert!(match_clock(e, s, &slept).is_err());
        // earwig's own clock set back between the two.
        let back = brackets(5_000_000, 5_000_100, 1_000_000, 1_000_100);
        assert!(match_clock(s, e, &back).unwrap_err().contains("backwards"));
    }

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../tests/fixtures/profile/node_cpuprofile.json"
        ))
        .unwrap()
    }

    /// A match with no offset and no error (times stay V8's).
    fn same_clock(v: &Value) -> ClockMatch {
        let s = v["startTime"].as_f64().unwrap();
        let e = v["endTime"].as_f64().unwrap();
        let b = brackets(s as u64, s as u64, e as u64, e as u64);
        match_clock(s, e, &b).unwrap()
    }

    #[test]
    fn a_real_profile_keeps_each_samples_time_and_stack() {
        let v = fixture();
        let m = same_clock(&v);
        let t = timeline_from_cpuprofile(&v, 7, "node (pid 7)", &m).unwrap();
        let samples = v["samples"].as_array().unwrap().len();
        assert_eq!(t.len(), samples);
        assert!(!t.cut);
        assert_eq!(t.source, ProfileSource::NodeInspector);
        assert_eq!(t.start_us, v["startTime"].as_u64().unwrap());
        // The times are V8's, from the start, in order (V8's deltas may
        // step back a little; never before the start).
        let deltas: f64 = v["timeDeltas"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_f64().unwrap())
            .sum();
        assert_eq!(u64::from(*t.at_us.last().unwrap()), deltas as u64);
        // The time between samples, without the sampler's start.
        assert!((1000..2000).contains(&t.interval_us), "{}", t.interval_us);
        // Stacks are root first, without V8's root, on the JS thread.
        let slow = t
            .frames
            .iter()
            .position(|f| f.function == "slowChecksum")
            .unwrap() as u32;
        let f = &t.frames[slow as usize];
        assert!(f.source.as_deref().unwrap().starts_with("slow.js:"));
        assert_eq!(f.origin, Some(CodeOrigin::App));
        assert_eq!(f.namespace.as_deref(), Some("your code"));
        assert!(t.stacks.iter().all(|s| s.thread == JS_THREAD));
        assert!(t.frames.iter().all(|f| f.function != "(root)"));
        let idle = t.frames.iter().find(|f| f.function == "(idle)").unwrap();
        assert!(idle.waiting && idle.origin == Some(CodeOrigin::Runtime));
        // Cut to the whole window, it says what the totals say.
        let mut p = profile_from_cpuprofile(&v, 7, t.start_us / 1000).unwrap();
        p.timelines.push(t.clone());
        let s = crate::profile::timeline::slice_call(
            std::slice::from_ref(&p),
            t.start_us / 1000,
            (t.start_us + t.span_us) / 1000 + 1,
        );
        let ps = &s.processes[0];
        assert_eq!(ps.samples, samples as u64);
        let sliced = ps
            .functions
            .iter()
            .find(|f| f.function == "slowChecksum")
            .unwrap();
        // The samples themselves, not the totals' `hitCount` (V8's two
        // counts differ by a sample or two: 744 and 746 here).
        let ids: Vec<u64> = v["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["callFrame"]["functionName"] == "slowChecksum")
            .map(|n| n["id"].as_u64().unwrap())
            .collect();
        let sampled = v["samples"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| ids.contains(&s.as_u64().unwrap()))
            .count();
        assert_eq!(sliced.self_samples, sampled as u64);
        assert_eq!(ps.clock_error_us, 0);
        // Half the window has about half the samples.
        let half = crate::profile::timeline::slice_call(
            std::slice::from_ref(&p),
            t.start_us / 1000,
            (t.start_us + t.span_us / 2) / 1000,
        );
        let n = half.processes[0].samples as f64;
        assert!((n / samples as f64 - 0.5).abs() < 0.1, "{n} of {samples}");
    }

    #[test]
    fn script_names_lose_their_query_and_packages_are_named() {
        let v = json!({
            "nodes": [
                {"id": 1, "callFrame": {"functionName": "(root)", "url": ""}, "children": [2]},
                {"id": 2, "callFrame": {"functionName": "handle", "url": "https://cdn.example/app.js?token=s3cret#frag", "lineNumber": 9}, "children": [3]},
                {"id": 3, "callFrame": {"functionName": "parse", "url": "file:///srv/app/node_modules/@scope/pkg/lib/p.js", "lineNumber": 0}, "children": [4]},
                {"id": 4, "callFrame": {"functionName": "readSync", "url": "node:fs", "lineNumber": 3}}
            ],
            "startTime": 0, "endTime": 3000,
            "samples": [2, 3, 4], "timeDeltas": [1000, 1000, 1000]
        });
        let t = timeline_from_cpuprofile(&v, 1, "node (pid 1)", &same_clock(&v)).unwrap();
        let text = serde_json::to_string(&t).unwrap();
        assert!(!text.contains("s3cret") && !text.contains("frag"), "{text}");
        let by = |n: &str| t.frames.iter().find(|f| f.function == n).unwrap();
        assert_eq!(by("handle").source.as_deref(), Some("app.js:10"));
        assert_eq!(by("handle").origin, Some(CodeOrigin::App));
        assert_eq!(by("parse").namespace.as_deref(), Some("@scope/pkg"));
        assert_eq!(by("parse").origin, Some(CodeOrigin::Library));
        assert_eq!(by("readSync").origin, Some(CodeOrigin::Stdlib));
        // The deepest stack: handle → parse → readSync.
        let deep = &t.stacks[t.stack[2] as usize];
        let names: Vec<&str> = deep
            .frames
            .iter()
            .map(|f| t.frames[*f as usize].function.as_str())
            .collect();
        assert_eq!(names, ["handle", "parse", "readSync"]);
        assert_eq!(t.at_us, [1000, 2000, 3000]);
        // The totals drop the query too.
        let p = profile_from_cpuprofile(&v, 1, 0).unwrap();
        assert!(!serde_json::to_string(&p).unwrap().contains("s3cret"));
    }

    #[test]
    fn a_timeline_keeps_at_most_its_bound_and_says_so() {
        let n = MAX_TIMELINE_SAMPLES + 10;
        let v = json!({
            "nodes": [
                {"id": 1, "callFrame": {"functionName": "(root)", "url": ""}, "children": [2]},
                {"id": 2, "callFrame": {"functionName": "spin", "url": "file:///a/s.js", "lineNumber": 1}}
            ],
            "startTime": 0, "endTime": n as u64 * 100,
            "samples": vec![2; n], "timeDeltas": vec![100; n]
        });
        let t = timeline_from_cpuprofile(&v, 1, "node (pid 1)", &same_clock(&v)).unwrap();
        assert!(t.cut);
        assert_eq!(t.len(), MAX_TIMELINE_SAMPLES);
        // About 8 bytes a sample: two of them fit the list's budget.
        assert!(t.heap_bytes() < MAX_TIMELINE_SAMPLES * 8 + 4096);
        // Samples naming nodes the profile lacks, and garbage, are
        // dropped, not a panic.
        let v = json!({
            "nodes": [{"id": 1, "callFrame": {"functionName": "(root)"}}, {"id": 2, "callFrame": {"functionName": "f", "url": "x.js"}}],
            "startTime": 0, "endTime": 10,
            "samples": [99, "x", 2, 1], "timeDeltas": [1, 1, 1, 1]
        });
        let t = timeline_from_cpuprofile(&v, 1, "n", &same_clock(&v)).unwrap();
        assert_eq!(t.len(), 1);
        assert!(timeline_from_cpuprofile(&json!({}), 1, "n", &same_clock(&v)).is_none());
    }

    /// Kills its node when dropped, whatever the test did.
    struct Child(std::process::Child);

    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Against a real node this test starts (its inspector on a free
    /// loopback port): the true offset between V8's clock and earwig's
    /// lies inside both brackets, and earwig's placement is within the
    /// error it states.
    ///
    /// The truth comes from node, at the edges of the wall clock's
    /// milliseconds: spin until `Date.now()` ticks, then read
    /// `process.hrtime` (the clock V8's profile uses). Reading late only
    /// lowers `tick·1000 − hrtime`, so the largest of many is the offset,
    /// low by the few µs between the two reads ([`TICK_READ_US`]).
    /// (`performance.timeOrigin` is no truth: node pairs the wall and
    /// monotonic clocks once at start, measured 12 to 25 µs off.)
    #[test]
    fn the_inspector_clock_is_placed_within_its_stated_error() {
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        /// How late the reference may read `hrtime` after the tick.
        const TICK_READ_US: f64 = 10.0;
        let script = "const tick = () => { let best = -Infinity; \
                        for (let k = 0; k < 4; k++) { \
                          const d0 = Date.now(); let d; while ((d = Date.now()) === d0) {} \
                          const h = Number(process.hrtime.bigint() / 1000n); \
                          best = Math.max(best, d * 1000 - h); } \
                        return best; }; \
                      setInterval(() => console.log('tick ' + tick()), 40); \
                      setInterval(() => { let t = 0; for (let i = 0; i < 200000; i++) t += i % 7; }, 5);";
        let spawned = Command::new("node")
            .args(["--inspect=127.0.0.1:0", "-e", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let Ok(child) = spawned else {
            println!("SKIPPED: node is not installed");
            return;
        };
        let mut child = Child(child);
        let pid = child.0.id();
        let stderr = std::io::BufReader::new(child.0.stderr.take().unwrap());
        let mut port = None;
        for line in stderr.lines().take(5) {
            let line = line.unwrap();
            if let Some(p) = ports_from_log(std::slice::from_ref(&line)).first() {
                port = Some(*p);
                break;
            }
        }
        let port = port.expect("node printed its inspector port");
        let best = std::sync::Arc::new(std::sync::Mutex::new(f64::NEG_INFINITY));
        let b2 = std::sync::Arc::clone(&best);
        let stdout = std::io::BufReader::new(child.0.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if let Some(v) = line
                    .strip_prefix("tick ")
                    .and_then(|v| v.parse::<f64>().ok())
                {
                    let mut t = b2.lock().unwrap();
                    *t = t.max(v);
                }
            }
        });
        let (ws_url, title) = probe(port).expect("the inspector answers");
        let insp = Inspector {
            pid,
            port,
            ws_url,
            title,
        };
        let guard = ToolGuard::new();
        let mut seen = Vec::new();
        for _ in 0..3 {
            let (raw, b) = record(&insp, Duration::from_millis(700), 1000, &guard).unwrap();
            let s = raw["startTime"].as_f64().unwrap();
            let e = raw["endTime"].as_f64().unwrap();
            let m = match_clock(s, e, &b).unwrap();
            let truth = *best.lock().unwrap();
            assert!(truth.is_finite(), "node printed no ticks");
            // The truth is in [truth, truth + TICK_READ_US].
            let inside = |sent: u64, answered: u64, v8: f64| {
                let (lo, hi) = (sent as f64 - v8, answered as f64 - v8);
                assert!(
                    lo <= truth + TICK_READ_US && truth <= hi,
                    "the true offset is outside a bracket: [{:.0}, {:.0}] µs from it",
                    lo - truth,
                    hi - truth
                );
            };
            inside(b.start_sent_us, b.start_answered_us, s);
            inside(b.stop_sent_us, b.stop_answered_us, e);
            let off = m.wall_us(s) - s - truth;
            let err = m.error_us as f64;
            seen.push((m.error_us, off.round() as i64, b.slew_us));
            assert!(
                off >= -err && off <= err + TICK_READ_US,
                "placed {off:.0} µs off, stated ±{} µs",
                m.error_us
            );
            assert!(m.error_us <= MAX_CLOCK_ERROR_US);
        }
        println!("CLOCK real node (stated ±µs, measured µs, slew µs): {seen:?}");
    }

    /// earwig's own inspector connections: a bounded record, let go after
    /// a day unused, and only the exact pair counts.
    #[test]
    fn earwigs_own_inspector_connections_are_bounded_and_let_go() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let theirs = l.local_addr().unwrap();
        let mut set = crate::aging::AgedSet::new(MAX_OWN_CONNECTIONS);
        let mut held = Vec::new();
        let day = crate::aging::UNUSED_MS;
        for i in 0..MAX_OWN_CONNECTIONS + 40 {
            let s = TcpStream::connect(theirs).unwrap();
            let accepted = l.accept().unwrap().0;
            note_own(&mut set, &s, 1000 + i as u64);
            held.push((s, accepted));
        }
        assert!(set.len() <= MAX_OWN_CONNECTIONS, "{}", set.len());
        let last = &held.last().unwrap().0;
        let key = (last.local_addr().unwrap(), theirs);
        assert!(set.contains(&key, 2000));
        // The other way round is not earwig's.
        assert!(!set.contains(&(theirs, key.0), 2000));
        // A day unused: gone at the next sweep.
        set.sweep(2000 + day);
        assert_eq!(set.len(), 0);
        // The process-wide record answers for a marked stream.
        mark_own(last);
        assert!(is_own_connection(theirs, key.0));
        assert!(!is_own_connection(key.0, theirs));
    }

    /// Node's per-sample times live under the same bounds as the agent's:
    /// the 16 MB budget sheds the oldest windows first, a window unread
    /// for a day lets its times go, and a call in a shed window says so.
    #[test]
    fn node_timelines_are_bounded_like_the_agents() {
        use crate::profile::timeline::{expire, keep_budget_of, slice_call};
        let v = fixture();
        let m = same_clock(&v);
        let t = timeline_from_cpuprofile(&v, 7, "node (pid 7)", &m).unwrap();
        let start_ms = t.start_us / 1000;
        let mut ps: Vec<ProfileSample> = (0..4u64)
            .map(|i| {
                let mut p = profile_from_cpuprofile(&v, 7, start_ms + i * 10_000).unwrap();
                let mut t = t.clone();
                t.start_us += i * 10_000_000;
                p.timelines.push(t);
                p
            })
            .collect();
        let one = ps[0].timeline_bytes();
        assert!(one > 4 * 1024, "{one}");
        assert!(keep_budget_of(&mut ps, one * 2));
        let kept: Vec<bool> = ps.iter().map(|p| !p.timelines.is_empty()).collect();
        assert_eq!(kept, [false, false, true, true]);
        // The first window's calls now say their samples were let go.
        let s = slice_call(&ps, start_ms + 1, start_ms + 50);
        assert!(s.processes.is_empty());
        assert_eq!(s.shed_windows, 1);
        // A day unread: the rest go too; the totals stay.
        let day = crate::aging::UNUSED_MS;
        let now = start_ms + day + 60_000;
        assert_eq!(expire(&mut ps, now - day, |_| 0), 2);
        assert!(
            ps.iter()
                .all(|p| p.timelines.is_empty() && !p.functions.is_empty())
        );
    }
}
