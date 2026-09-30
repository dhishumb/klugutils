//! Per-profile connection settings: reserved keys in a profile's `http`
//! part that shape how a send connects rather than what it sends.
//!
//! | key | value | does |
//! | --- | --- | --- |
//! | `_timeout_ms` | ms, `0` = none | replaces the request's timeout |
//! | `_redirects` | `true` / `false` / a number | follow (up to N) or not |
//! | `_proxy` | a URL (`http://host:3128`) | every request through it |
//! | `_tls_verify` | `false` / `no` / `0` / `off` | accept any certificate |
//!
//! The active profile's value wins, then the `shared` profile's, then the
//! request's own Settings sub-tab. A value that doesn't parse is ignored
//! (and named in `Conn::notes`). The keys are ordinary vars otherwise:
//! `{{_proxy}}` resolves like any other.

use crate::HttpTab;

/// The reserved keys.
pub(crate) const KEYS: [&str; 4] = ["_timeout_ms", "_redirects", "_proxy", "_tls_verify"];

/// How one send connects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Conn {
    pub timeout_ms: u64,
    pub follow_redirects: bool,
    pub max_redirects: u32,
    pub proxy: Option<String>,
    pub tls_verify: bool,
    /// What the profile set, for the Settings sub-tab (`timeout 200 ms`).
    pub from_profile: Vec<String>,
    /// Reserved keys whose value didn't parse.
    pub notes: Vec<String>,
}

impl Conn {
    /// The request's own settings, with nothing from a profile.
    pub(crate) fn plain(timeout_ms: u64, follow_redirects: bool, max_redirects: u32) -> Self {
        Conn {
            timeout_ms,
            follow_redirects,
            max_redirects,
            proxy: None,
            tls_verify: true,
            from_profile: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// The request's settings with the profile's reserved keys over them
    /// (`get` looks a key up in the profile).
    pub(crate) fn resolve(
        timeout_ms: u64,
        follow_redirects: bool,
        max_redirects: u32,
        get: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let mut c = Conn::plain(timeout_ms, follow_redirects, max_redirects);
        if let Some(v) = get("_timeout_ms") {
            match v.trim().parse::<u64>() {
                Ok(ms) => {
                    c.timeout_ms = ms;
                    c.from_profile.push(format!("timeout {ms} ms"));
                }
                Err(_) => c.notes.push(format!("_timeout_ms `{v}` is not a number")),
            }
        }
        if let Some(v) = get("_redirects") {
            match v.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "on" | "1" => {
                    c.follow_redirects = true;
                    c.from_profile.push("redirects on".into());
                }
                "false" | "no" | "off" | "0" => {
                    c.follow_redirects = false;
                    c.from_profile.push("redirects off".into());
                }
                n => match n.parse::<u32>() {
                    Ok(n) => {
                        c.follow_redirects = true;
                        c.max_redirects = n;
                        c.from_profile.push(format!("redirects up to {n}"));
                    }
                    Err(_) => c.notes.push(format!("_redirects `{v}`: true / false / N")),
                },
            }
        }
        if let Some(v) = get("_proxy").filter(|v| !v.trim().is_empty()) {
            c.from_profile.push(format!("proxy {}", v.trim()));
            c.proxy = Some(v.trim().to_string());
        }
        if let Some(v) = get("_tls_verify") {
            match v.trim().to_ascii_lowercase().as_str() {
                "false" | "no" | "off" | "0" => {
                    c.tls_verify = false;
                    c.from_profile.push("tls verify off".into());
                }
                "true" | "yes" | "on" | "1" => {}
                _ => c.notes.push(format!("_tls_verify `{v}`: true / false")),
            }
        }
        c
    }

    /// A reqwest client for this connection, shared by every send with the
    /// same settings (a client is an `Arc`: cloning it is cheap, and its
    /// pool keeps connections alive between sends). Building one costs a
    /// TLS root store - ~0.1 s in a debug build, seconds the first time -
    /// which the old per-send build paid on every `s`. `timeout` bounds the
    /// connect only: the send bounds the headers and body itself, so a
    /// stream can outlive it.
    pub(crate) fn client(&self) -> Result<reqwest::Client, String> {
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock};
        type Key = (u64, bool, u32, Option<String>, bool);
        static CLIENTS: OnceLock<Mutex<HashMap<Key, reqwest::Client>>> = OnceLock::new();
        let key: Key = (
            self.timeout_ms,
            self.follow_redirects,
            self.max_redirects,
            self.proxy.clone(),
            self.tls_verify,
        );
        let cache = CLIENTS.get_or_init(Default::default);
        if let Some(c) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Ok(c.clone());
        }
        // Built outside the lock: another session's send doesn't wait.
        let c = self.build()?;
        let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= 32 {
            map.clear();
        }
        Ok(map.entry(key).or_insert(c).clone())
    }

    fn build(&self) -> Result<reqwest::Client, String> {
        let mut b = reqwest::Client::builder();
        if self.timeout_ms > 0 {
            b = b.connect_timeout(std::time::Duration::from_millis(self.timeout_ms));
        }
        b = b.redirect(if self.follow_redirects && self.max_redirects > 0 {
            reqwest::redirect::Policy::limited(self.max_redirects as usize)
        } else {
            reqwest::redirect::Policy::none()
        });
        if !self.tls_verify {
            b = b.danger_accept_invalid_certs(true);
        }
        if let Some(p) = &self.proxy {
            b = b.proxy(reqwest::Proxy::all(p).map_err(|e| format!("_proxy `{p}`: {e}"))?);
        }
        b.build().map_err(|e| format!("client: {e}"))
    }
}

impl HttpTab {
    /// A key from the active profile's `http` part, else `shared`'s.
    pub(crate) fn profile_http_var(&self, key: &str) -> Option<String> {
        let find = |e: &crate::Env| {
            e.http
                .iter()
                .find(|p| p.key == key)
                .map(|p| p.value.clone())
        };
        if let Some(v) = self
            .active_env
            .and_then(|i| self.envs.get(i))
            .and_then(find)
        {
            return Some(v);
        }
        self.envs
            .iter()
            .find(|e| e.name == kludge_storage::SHARED_PROFILE && e.name != self.env_active)
            .and_then(find)
    }

    /// The live request's connection: its Settings sub-tab under the
    /// profile's reserved keys.
    pub(crate) fn live_conn(&self) -> Conn {
        self.conn_for(self.timeout_ms, self.follow_redirects, self.max_redirects)
    }

    /// A connection for a request with these settings.
    pub(crate) fn conn_for(&self, timeout_ms: u64, follow: bool, max: u32) -> Conn {
        Conn::resolve(timeout_ms, follow, max, |k| self.profile_http_var(k))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_keys_override_the_request() {
        let get = |k: &str| match k {
            "_timeout_ms" => Some("250".to_string()),
            "_redirects" => Some("3".to_string()),
            "_proxy" => Some(" http://127.0.0.1:3128 ".to_string()),
            "_tls_verify" => Some("off".to_string()),
            _ => None,
        };
        let c = Conn::resolve(30_000, false, 10, get);
        assert_eq!(
            (
                c.timeout_ms,
                c.follow_redirects,
                c.max_redirects,
                c.tls_verify
            ),
            (250, true, 3, false)
        );
        assert_eq!(c.proxy.as_deref(), Some("http://127.0.0.1:3128"));
        assert_eq!(c.from_profile.len(), 4);
        assert!(c.client().is_ok());
        let c = Conn::resolve(30_000, true, 10, |k| {
            (k == "_redirects" || k == "_timeout_ms").then(|| "nope".to_string())
        });
        assert_eq!((c.timeout_ms, c.follow_redirects), (30_000, true));
        assert_eq!(c.notes.len(), 2);
        let c = Conn::resolve(30_000, true, 10, |k| {
            (k == "_redirects").then(|| "false".into())
        });
        assert!(!c.follow_redirects);
    }
}
