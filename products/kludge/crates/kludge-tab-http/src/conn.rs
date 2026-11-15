//! Per-profile connection settings: reserved keys in a profile's `http`
//! part that shape how a send connects rather than what it sends.
//!
//! | key | value | does |
//! | --- | --- | --- |
//! | `_timeout_ms` | ms, `0` = none | replaces the request's timeout |
//! | `_redirects` | `true` / `false` / a number | follow (up to N) or not |
//! | `_proxy` | a URL (`http://host:3128`) | every request through it |
//! | `_tls_verify` | `false` / `no` / `0` / `off` | accept any certificate |
//! | `_client_cert` | a PEM file (certificate chain, and the key unless `_client_key`) | the client certificate (mutual TLS) |
//! | `_client_key` | a PEM file (PKCS#8 / RSA / EC key) | the client certificate's key, when it is a file of its own |
//! | `_client_cert_password` | the PKCS#12 password | refused with how to convert: PKCS#12 needs a native TLS stack kludge doesn't ship |
//! | `_ca_cert` | a PEM file (one or more certificates) | trusted on top of the built-in roots |
//!
//! Paths are relative to the session's directory (`~/` is the home).
//!
//! The active profile's value wins, then the `shared` profile's, then the
//! request's own Settings sub-tab. A value that doesn't parse is ignored
//! (and named in `Conn::notes`). The keys are ordinary vars otherwise:
//! `{{_proxy}}` resolves like any other.

use crate::HttpTab;

/// The reserved keys.
pub(crate) const KEYS: [&str; 8] = [
    "_timeout_ms",
    "_redirects",
    "_proxy",
    "_tls_verify",
    "_client_cert",
    "_client_key",
    "_client_cert_password",
    "_ca_cert",
];

/// How one send connects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Conn {
    pub timeout_ms: u64,
    pub follow_redirects: bool,
    pub max_redirects: u32,
    pub proxy: Option<String>,
    pub tls_verify: bool,
    /// `_client_cert`: the client certificate's PEM file.
    pub client_cert: Option<String>,
    /// `_client_key`: its key, when not in the same file.
    pub client_key: Option<String>,
    /// `_client_cert_password` is set (a PKCS#12 file: refused at build).
    pub pkcs12_password: bool,
    /// `_ca_cert`: extra trusted roots (PEM).
    pub ca_cert: Option<String>,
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
            client_cert: None,
            client_key: None,
            pkcs12_password: false,
            ca_cert: None,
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
        let path = |k: &str| {
            get(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        if let Some(p) = path("_client_cert") {
            c.from_profile.push(format!("client cert {p}"));
            c.client_cert = Some(p);
        }
        if let Some(p) = path("_client_key") {
            c.from_profile.push(format!("client key {p}"));
            c.client_key = Some(p);
        }
        if path("_client_cert_password").is_some() {
            c.pkcs12_password = true;
        }
        if let Some(p) = path("_ca_cert") {
            c.from_profile.push(format!("CA {p}"));
            c.ca_cert = Some(p);
        }
        c
    }

    /// Relative certificate paths made absolute against `base` (the
    /// session's directory); `~/` against the home.
    pub(crate) fn rooted(mut self, base: &std::path::Path) -> Self {
        let fix = |p: &mut Option<String>| {
            if let Some(v) = p.as_mut() {
                *v = root_path(v, base);
            }
        };
        fix(&mut self.client_cert);
        fix(&mut self.client_key);
        fix(&mut self.ca_cert);
        self
    }

    /// The certificate files with their modification times: part of the
    /// client cache key, so a replaced file builds a new client.
    fn cert_stamp(&self) -> Vec<(String, u128)> {
        [&self.client_cert, &self.client_key, &self.ca_cert]
            .into_iter()
            .flatten()
            .map(|p| {
                let t = std::fs::metadata(p)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                (p.clone(), t)
            })
            .collect()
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
        type Key = (
            u64,
            bool,
            u32,
            Option<String>,
            bool,
            Vec<(String, u128)>,
            bool,
        );
        static CLIENTS: OnceLock<Mutex<HashMap<Key, reqwest::Client>>> = OnceLock::new();
        let key: Key = (
            self.timeout_ms,
            self.follow_redirects,
            self.max_redirects,
            self.proxy.clone(),
            self.tls_verify,
            self.cert_stamp(),
            self.pkcs12_password,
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
        let read = |k: &str, p: &str| std::fs::read(p).map_err(|e| format!("{k} `{p}`: {e}"));
        // The TLS keys select rustls. A PEM identity is rustls's, and the
        // full build also pulls in a native-TLS backend (fastembed ->
        // hf-hub turns on reqwest's `default-tls`), which reqwest picks by
        // default: it can't take that identity, and macOS's verifier adds
        // rules of its own to a private CA's certificates (a validity
        // cap). rustls applies the PEM roots the same on every platform.
        if self.client_cert.is_some() || self.ca_cert.is_some() {
            b = b.use_rustls_tls();
        }
        if let Some(cert) = &self.client_cert {
            let lower = cert.to_ascii_lowercase();
            if self.pkcs12_password || lower.ends_with(".p12") || lower.ends_with(".pfx") {
                return Err(format!(
                    "_client_cert `{cert}`: PKCS#12 needs a native TLS stack kludge doesn't ship - convert it to PEM: openssl pkcs12 -in {cert} -nodes -out client.pem (then _client_cert = client.pem)"
                ));
            }
            let mut pem = read("_client_cert", cert)?;
            if let Some(key) = &self.client_key {
                pem.push(b'\n');
                pem.extend(read("_client_key", key)?);
            }
            let id = reqwest::Identity::from_pem(&pem).map_err(|e| {
                format!("_client_cert `{cert}`: {e} (a PEM certificate and its key)")
            })?;
            b = b.identity(id);
        }
        if let Some(ca) = &self.ca_cert {
            let pem = read("_ca_cert", ca)?;
            let certs = reqwest::Certificate::from_pem_bundle(&pem)
                .map_err(|e| format!("_ca_cert `{ca}`: {e}"))?;
            if certs.is_empty() {
                return Err(format!("_ca_cert `{ca}`: no PEM certificate in it"));
            }
            for c in certs {
                b = b.add_root_certificate(c);
            }
        }
        b.build().map_err(|e| format!("client: {e}"))
    }
}

/// `p` made absolute: `~/` against the home, a relative path against
/// `base`.
fn root_path(p: &str, base: &std::path::Path) -> String {
    if let Some(rest) = p.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return std::path::Path::new(&home)
            .join(rest)
            .to_string_lossy()
            .into_owned();
    }
    let path = std::path::Path::new(p);
    if path.is_absolute() {
        p.to_string()
    } else {
        base.join(path).to_string_lossy().into_owned()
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
        Conn::resolve(timeout_ms, follow, max, |k| self.profile_http_var(k)).rooted(self.ctx.cwd())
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
