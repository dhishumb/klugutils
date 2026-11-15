//! A bundled RPC script that runs only while it is used (`ermine-extras`).
//!
//! The bundle carries the script's manifest ([`Manifest`], written by `ermine-extras
//! --manifest` at bundle time): the `command.register` parameters and the default
//! bindings the script would send. The browser registers those commands as placeholders
//! and binds the keys (where they are free) at startup, without the process. The first
//! invocation of a placeholder starts the script; the invocation waits ([`Starter`])
//! until the script registers that command, which replaces the placeholder, and is then
//! forwarded to it. The script exits after a while without invocations; its commands go
//! with its connection and the placeholders come back, so the next use starts it again.

use serde_json::{Map, Value};
use std::time::{Duration, Instant};

/// How long a started script has to register the command it was started for.
pub const START_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the script runs on without an invocation before it exits.
pub const IDLE_EXIT: Duration = Duration::from_secs(600);

/// [`IDLE_EXIT`], or the seconds a test knob names (`ERMINE_EXTRAS_IDLE_SECS`); 0 and
/// junk keep the default.
pub fn idle_exit(knob: Option<&str>) -> Duration {
    knob.and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
        .map_or(IDLE_EXIT, Duration::from_secs)
}

/// A key the script binds where nothing binds it yet (`keys.bind` with `if_unbound`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub mode: String,
    pub key: String,
    pub command: String,
}

/// What the script registers: `command.register` params, and its default bindings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Manifest {
    pub commands: Vec<Map<String, Value>>,
    pub bindings: Vec<Binding>,
}

impl Manifest {
    /// `{"commands": [{name, desc?, args?, ...}], "bindings": [{key, command, mode?}]}`.
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("manifest: {e}"))?;
        let mut m = Manifest::default();
        for c in v["commands"].as_array().into_iter().flatten() {
            let c = c
                .as_object()
                .filter(|c| c.get("name").and_then(Value::as_str).is_some())
                .ok_or("manifest: a command without a name")?;
            m.commands.push(c.clone());
        }
        for b in v["bindings"].as_array().into_iter().flatten() {
            let field = |k: &str| b[k].as_str().map(str::to_string);
            let (Some(key), Some(command)) = (field("key"), field("command")) else {
                return Err("manifest: a binding needs key and command".into());
            };
            m.bindings.push(Binding {
                mode: field("mode").unwrap_or_else(|| "normal".into()),
                key,
                command,
            });
        }
        if m.commands.is_empty() {
            return Err("manifest: no commands".into());
        }
        Ok(m)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.commands
            .iter()
            .filter_map(|c| c.get("name").and_then(Value::as_str))
    }

    pub fn has(&self, name: &str) -> bool {
        self.names().any(|n| n == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proc {
    /// No process.
    Stopped,
    /// Started, nothing registered yet.
    Starting,
    /// Registered its commands at least once; it may be on its way out (idle exit).
    Up,
}

/// The script's process and the invocations waiting for it. `T` is what the shell needs
/// to forward or fail an invocation later.
#[derive(Debug)]
pub struct Starter<T> {
    proc: Proc,
    /// `(command, invocation)` in the order they came.
    queued: Vec<(String, T)>,
    /// When the queued invocations fail; set while any wait.
    deadline: Option<Instant>,
}

impl<T> Default for Starter<T> {
    fn default() -> Self {
        Self {
            proc: Proc::Stopped,
            queued: Vec::new(),
            deadline: None,
        }
    }
}

impl<T> Starter<T> {
    /// A placeholder was invoked: queue the invocation. True when the process must be
    /// started now. A process that is still up (it went idle and is exiting) is waited for:
    /// [`exited`](Self::exited) starts the next one.
    pub fn invoke(&mut self, name: &str, item: T, now: Instant) -> bool {
        self.queued.push((name.to_string(), item));
        self.deadline.get_or_insert(now + START_TIMEOUT);
        if self.proc == Proc::Stopped {
            self.proc = Proc::Starting;
            return true;
        }
        false
    }

    /// The script registered `name`: the invocations of it that wait, in order.
    pub fn registered(&mut self, name: &str) -> Vec<T> {
        if self.proc == Proc::Starting {
            self.proc = Proc::Up;
        }
        let (now, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queued)
            .into_iter()
            .partition(|(n, _)| n == name);
        self.queued = later;
        if self.queued.is_empty() {
            self.deadline = None;
        }
        now.into_iter().map(|(_, t)| t).collect()
    }

    /// The process exited. `Ok(true)`: invocations wait for a process that had registered
    /// and went (idle exit), start another one. `Err(..)`: it went before registering
    /// anything, the waiting invocations fail.
    pub fn exited(&mut self) -> Result<bool, Vec<(String, T)>> {
        let was = std::mem::replace(&mut self.proc, Proc::Stopped);
        if self.queued.is_empty() {
            return Ok(false);
        }
        if was == Proc::Up {
            self.proc = Proc::Starting;
            return Ok(true);
        }
        self.deadline = None;
        Err(std::mem::take(&mut self.queued))
    }

    /// The start timed out at `now`: the waiting invocations, which fail.
    pub fn expired(&mut self, now: Instant) -> Vec<(String, T)> {
        if self.deadline.is_none_or(|d| d > now) {
            return Vec::new();
        }
        self.deadline = None;
        std::mem::take(&mut self.queued)
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// A process was started and has not exited.
    pub fn running(&self) -> bool {
        self.proc != Proc::Stopped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{
        "commands": [
            {"name": "prs", "desc": "Pick a pull request", "args": [{"name": "tab", "kind": "flag"}]},
            {"name": "jump", "desc": "Jump"}
        ],
        "bindings": [{"key": "<Space>o", "command": "jump"},
                     {"key": "<Space>p", "command": "prs", "mode": "normal"}]
    }"#;

    #[test]
    fn manifest_parses() {
        let m = Manifest::parse(MANIFEST).unwrap();
        assert_eq!(m.names().collect::<Vec<_>>(), ["prs", "jump"]);
        assert!(m.has("jump") && !m.has("term"));
        assert_eq!(m.commands[0]["args"][0]["kind"], "flag");
        assert_eq!(
            m.bindings[0],
            Binding {
                mode: "normal".into(),
                key: "<Space>o".into(),
                command: "jump".into()
            }
        );
        assert!(Manifest::parse("{}").is_err());
        assert!(Manifest::parse(r#"{"commands": [{"desc": "x"}]}"#).is_err());
        assert!(
            Manifest::parse(r#"{"commands": [{"name": "a"}], "bindings": [{"key": "x"}]}"#)
                .is_err()
        );
        assert!(Manifest::parse("not json").is_err());
    }

    #[test]
    fn idle_knob() {
        assert_eq!(idle_exit(None), IDLE_EXIT);
        assert_eq!(idle_exit(Some("5")), Duration::from_secs(5));
        assert_eq!(idle_exit(Some("0")), IDLE_EXIT);
        assert_eq!(idle_exit(Some("soon")), IDLE_EXIT);
    }

    #[test]
    fn first_invocation_starts_and_waits_for_its_command() {
        let now = Instant::now();
        let mut s = Starter::default();
        assert!(!s.running());
        assert!(s.invoke("jump", 1, now));
        assert!(s.running());
        // A second invocation while it starts does not start another process.
        assert!(!s.invoke("prs", 2, now));
        assert!(!s.invoke("jump", 3, now));
        assert_eq!(s.deadline(), Some(now + START_TIMEOUT));
        assert_eq!(s.registered("term"), Vec::<i32>::new());
        assert_eq!(s.registered("jump"), [1, 3]);
        assert!(s.deadline().is_some(), "prs still waits");
        assert_eq!(s.registered("prs"), [2]);
        assert_eq!(s.deadline(), None);
        assert!(s.running());
    }

    #[test]
    fn idle_exit_and_restart() {
        let now = Instant::now();
        let mut s: Starter<i32> = Starter::default();
        assert!(s.invoke("jump", 1, now));
        assert_eq!(s.registered("jump"), [1]);
        // Idle exit with nothing waiting: stopped, the next invocation starts it again.
        assert_eq!(s.exited(), Ok(false));
        assert!(!s.running());
        assert!(s.invoke("jump", 2, now));
        assert_eq!(s.registered("jump"), [2]);
        // An invocation that came while the idle process was going waits for the next one.
        assert!(!s.invoke("jump", 3, now));
        assert_eq!(s.exited(), Ok(true));
        assert!(s.running());
        assert_eq!(s.registered("jump"), [3]);
    }

    #[test]
    fn failed_start() {
        let now = Instant::now();
        let mut s = Starter::default();
        assert!(s.invoke("jump", 1, now));
        assert!(s.expired(now + START_TIMEOUT / 2).is_empty());
        assert_eq!(s.expired(now + START_TIMEOUT), [("jump".to_string(), 1)]);
        assert_eq!(s.deadline(), None);
        // Still starting (the process may yet come): a new invocation waits for it.
        assert!(!s.invoke("jump", 2, now));
        // It exits without registering: what waits fails, the next one starts afresh.
        assert_eq!(s.exited(), Err(vec![("jump".to_string(), 2)]));
        assert!(!s.running());
        assert!(s.invoke("prs", 3, now));
    }
}
