//! Authentication policy (milestone 4): the `auth.*` settings turned into Chromium switches
//! and answers for CEF's auth callbacks. (Chromium's auth preferences are not settable
//! through CEF's preference managers in this build, verified: `auth.schemes` is refused
//! and the delegate allowlist is unknown; the allowlists are startup switches instead.) CEF asks for credentials on its
//! IO thread and for client certificates on the UI thread, so the policy lives behind
//! locks that the shell refreshes whenever the config changes (`sync`).

use ermine_core::config::{Config, Value};
use ermine_core::urlmatch::UrlPattern;
use std::sync::RwLock;

/// A `.netrc` entry (`default` has an empty machine). Its `Debug` leaves the password out.
#[derive(Clone, PartialEq, Eq)]
pub struct NetrcEntry {
    pub machine: String,
    pub login: String,
    pub password: String,
}

/// `.netrc` tokens: `machine NAME login USER password PASS`, `default`, `macdef` blocks.
pub fn parse_netrc(text: &str) -> Vec<NetrcEntry> {
    let mut entries = Vec::new();
    let mut current: Option<NetrcEntry> = None;
    let mut tokens = text.lines().flat_map(|l| {
        let l = l.split('#').next().unwrap_or("");
        l.split_whitespace().map(str::to_string).collect::<Vec<_>>()
    });
    let mut in_macdef = false;
    while let Some(tok) = tokens.next() {
        if in_macdef {
            continue;
        }
        match tok.as_str() {
            "machine" => {
                if let Some(e) = current.take() {
                    entries.push(e);
                }
                current = Some(NetrcEntry {
                    machine: tokens.next().unwrap_or_default(),
                    login: String::new(),
                    password: String::new(),
                });
            }
            "default" => {
                if let Some(e) = current.take() {
                    entries.push(e);
                }
                current = Some(NetrcEntry {
                    machine: String::new(),
                    login: String::new(),
                    password: String::new(),
                });
            }
            "login" => {
                if let Some(e) = &mut current {
                    e.login = tokens.next().unwrap_or_default();
                }
            }
            "password" => {
                if let Some(e) = &mut current {
                    e.password = tokens.next().unwrap_or_default();
                }
            }
            "account" => {
                tokens.next();
            }
            "macdef" => in_macdef = true,
            _ => {}
        }
    }
    if let Some(e) = current {
        entries.push(e);
    }
    entries
}

impl std::fmt::Debug for NetrcEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetrcEntry")
            .field("machine", &self.machine)
            .field("login", &self.login)
            .field("password", &"<hidden>")
            .finish()
    }
}

/// The entry for `host` by name. A `default` entry answers no one: a browser is asked
/// for credentials by every site it visits, and `default` would hand its password to any
/// of them that answers with a 401.
fn lookup_netrc(entries: &[NetrcEntry], host: &str) -> Option<(String, String)> {
    entries
        .iter()
        .find(|e| !e.machine.is_empty() && e.machine.eq_ignore_ascii_case(host))
        .filter(|e| !e.login.is_empty())
        .map(|e| (e.login.clone(), e.password.clone()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Select {
    Ask,
    Auto,
    Never,
}

#[derive(Debug, Clone)]
pub struct CertRule {
    pub pattern: UrlPattern,
    pub issuer: Option<String>,
    pub subject: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CertPolicy {
    pub select: Select,
    pub rules: Vec<CertRule>,
}

/// What `on_select_client_certificate` should do with the offered identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertChoice {
    Pick(usize),
    None,
    Ask,
}

/// `certs` are `(subject, issuer)` display names in the order Chromium offered them.
pub fn choose_cert(
    policy: &CertPolicy,
    host: &str,
    port: i32,
    certs: &[(String, String)],
) -> CertChoice {
    if certs.is_empty() {
        return CertChoice::None;
    }
    let Ok(url) = url::Url::parse(&format!("https://{host}:{port}/")) else {
        return CertChoice::Ask;
    };
    for rule in &policy.rules {
        if !rule.pattern.matches(&url) {
            continue;
        }
        let hit = certs.iter().position(|(subject, issuer)| {
            rule.subject
                .as_ref()
                .is_none_or(|s| subject.contains(s.as_str()))
                && rule
                    .issuer
                    .as_ref()
                    .is_none_or(|i| issuer.contains(i.as_str()))
        });
        if let Some(i) = hit {
            return CertChoice::Pick(i);
        }
    }
    match policy.select {
        Select::Never => CertChoice::None,
        Select::Auto => CertChoice::Pick(0),
        Select::Ask if certs.len() == 1 => CertChoice::Pick(0),
        Select::Ask => CertChoice::Ask,
    }
}

struct State {
    netrc: Vec<NetrcEntry>,
    netrc_enabled: bool,
    certs: CertPolicy,
}

static STATE: RwLock<Option<State>> = RwLock::new(None);

/// Refresh the policy from the config (called from `Core::apply_config`).
pub fn sync(config: &Config) {
    let netrc_enabled = config.get_bool("auth.netrc.enabled");
    let netrc = if netrc_enabled {
        let path = match config.get("content.netrc_file") {
            Value::Str(p) if !p.is_empty() => crate::process::expand_user(&p),
            _ => format!("{}/.netrc", std::env::var("HOME").unwrap_or_default()),
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => parse_netrc(&text),
            Err(_) => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let select = match config.get_string("auth.client_cert.select").as_str() {
        "auto" => Select::Auto,
        "never" => Select::Never,
        _ => Select::Ask,
    };
    let mut rules = Vec::new();
    if let Value::List(items) = config.get("auth.client_cert.rules") {
        for item in items {
            let pattern = item.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
            match UrlPattern::parse(pattern) {
                Ok(pattern) => rules.push(CertRule {
                    pattern,
                    issuer: item
                        .get("issuer")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    subject: item
                        .get("subject")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                }),
                Err(e) => tracing::warn!("auth.client_cert.rules: {pattern:?}: {e}"),
            }
        }
    }
    *STATE.write().unwrap() = Some(State {
        netrc,
        netrc_enabled,
        certs: CertPolicy { select, rules },
    });
}

/// Credentials for `host` from netrc, if enabled and present.
pub fn netrc_credentials(host: &str) -> Option<(String, String)> {
    let guard = STATE.read().unwrap();
    let state = guard.as_ref()?;
    if !state.netrc_enabled {
        return None;
    }
    lookup_netrc(&state.netrc, host)
}

pub fn cert_choice(host: &str, port: i32, certs: &[(String, String)]) -> CertChoice {
    let guard = STATE.read().unwrap();
    match guard.as_ref() {
        Some(state) => choose_cert(&state.certs, host, port, certs),
        None => {
            if certs.len() == 1 {
                CertChoice::Pick(0)
            } else {
                CertChoice::Ask
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netrc() {
        let e = parse_netrc(
            "# comment\nmachine corp.example.com login alice password s3cret\n\
             machine other login bob\naccount x\ndefault login guest password guest\n\
             macdef init\nls\n",
        );
        assert_eq!(e.len(), 3);
        assert_eq!(
            lookup_netrc(&e, "CORP.example.com"),
            Some(("alice".into(), "s3cret".into()))
        );
        // `default` answers no host.
        assert_eq!(lookup_netrc(&e, "nowhere"), None);
        assert_eq!(lookup_netrc(&e, ""), None);
        assert!(!format!("{:?}", e[0]).contains("s3cret"));
        assert!(parse_netrc("").is_empty());
    }

    fn policy(select: Select, rules: Vec<(&str, Option<&str>, Option<&str>)>) -> CertPolicy {
        CertPolicy {
            select,
            rules: rules
                .into_iter()
                .map(|(p, s, i)| CertRule {
                    pattern: UrlPattern::parse(p).unwrap(),
                    subject: s.map(str::to_string),
                    issuer: i.map(str::to_string),
                })
                .collect(),
        }
    }

    #[test]
    fn certs() {
        let certs = vec![
            ("CN=alice".to_string(), "Corp CA".to_string()),
            ("CN=bob".to_string(), "Other CA".to_string()),
        ];
        let p = policy(
            Select::Ask,
            vec![("https://*.corp.example.com/*", None, Some("Other"))],
        );
        assert_eq!(
            choose_cert(&p, "login.corp.example.com", 443, &certs),
            CertChoice::Pick(1)
        );
        assert_eq!(
            choose_cert(&p, "elsewhere.net", 443, &certs),
            CertChoice::Ask
        );
        assert_eq!(
            choose_cert(&p, "elsewhere.net", 443, &certs[..1]),
            CertChoice::Pick(0)
        );
        assert_eq!(choose_cert(&p, "elsewhere.net", 443, &[]), CertChoice::None);
        let p = policy(Select::Never, vec![]);
        assert_eq!(choose_cert(&p, "x", 443, &certs), CertChoice::None);
        let p = policy(Select::Auto, vec![("https://x/*", Some("nobody"), None)]);
        assert_eq!(choose_cert(&p, "x", 443, &certs), CertChoice::Pick(0));
    }
}
