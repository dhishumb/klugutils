//! A local HTTPS-decrypting proxy, opt-in: show request and response
//! contents of apps the user deliberately points at earwig.
//!
//! Packet capture cannot read HTTPS. An app started with the proxy's
//! settings ([`env_vars`]) sends its requests through a forward proxy on
//! `127.0.0.1`, which terminates TLS with a certificate for the requested
//! host signed by earwig's **local CA**, opens its own verified TLS
//! connection to the real server (normal certificate validation against
//! the system roots, never disabled), relays the bytes both ways and
//! decodes the plaintext as HTTP/1.x, HTTP/2 or gRPC. Flows from it have
//! `proxied` and `decrypted` set.
//!
//! **Trust is the user's choice.** earwig never adds its CA to a keychain
//! or trust store. `earwig run --proxy` gives only the launched process
//! the CA, through per-process variables (`SSL_CERT_FILE`,
//! `NODE_EXTRA_CA_CERTS`, ...) pointing at a bundle of the system roots
//! plus the CA. [`trust_instructions`] prints, and does not run, the
//! commands to trust it system-wide and to undo that.
//!
//! The CA's private key is created on first use, stored with mode 0600
//! under [`ca_dir`], never printed and never exported; leaf certificates
//! live in memory only. Hosts that refuse earwig's certificate (pinning)
//! are reported; list them in [`ProxyOptions::passthrough`] to tunnel
//! them without decrypting. An already-running process cannot be
//! redirected: only processes started with the variables use the proxy.
//!
//! The server runs only with the cargo feature `proxy`; the types and
//! helpers here are always available.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

#[cfg(feature = "proxy")]
mod ca;
pub mod rc;
#[cfg(feature = "proxy")]
mod relay;
#[cfg(feature = "proxy")]
mod server;
pub mod shared;
pub mod shell;
#[cfg(test)]
mod shell_tests;
#[cfg(all(test, feature = "proxy"))]
mod tests;

#[cfg(feature = "proxy")]
pub use ca::LocalCa;
#[cfg(feature = "proxy")]
pub use server::{Proxy, ProxyEvent};

/// Environment variable that overrides where the local CA lives.
pub const CA_DIR_ENV: &str = "EARWIG_CA_DIR";
/// File name of the CA certificate (public; safe to share).
pub const CA_CERT_FILE: &str = "earwig-ca.pem";
/// File name of the CA private key (mode 0600; never share).
pub const CA_KEY_FILE: &str = "earwig-ca-key.pem";
/// File name of the bundle: system roots plus the CA, for the variables
/// that replace the root set.
pub const CA_BUNDLE_FILE: &str = "earwig-ca-bundle.pem";
/// Metadata of the CA (name, expiry).
pub const CA_META_FILE: &str = "earwig-ca.json";

/// How to run the proxy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyOptions {
    /// Port on 127.0.0.1; 0 picks a free one.
    pub port: u16,
    /// Hosts tunnelled without decryption: `example.com` (that host) or
    /// `.example.com` / `*.example.com` (it and its subdomains).
    pub passthrough: Vec<String>,
    /// Where the CA lives; `None` uses [`ca_dir`].
    pub ca_dir: Option<PathBuf>,
    /// Keep credentials (`Authorization`, cookies, ...) in decoded
    /// traffic instead of redacting them.
    pub reveal_secrets: bool,
    /// Trust the system's root certificates for upstream servers.
    pub system_roots: bool,
    /// Additional trusted roots for upstream servers (DER), e.g. a
    /// corporate CA.
    pub extra_roots: Vec<Vec<u8>>,
    /// Client connections handled at once; more are refused.
    pub max_connections: usize,
}

impl Default for ProxyOptions {
    fn default() -> Self {
        ProxyOptions {
            port: 0,
            passthrough: Vec::new(),
            ca_dir: None,
            reveal_secrets: false,
            system_roots: true,
            extra_roots: Vec::new(),
            max_connections: 256,
        }
    }
}

impl ProxyOptions {
    /// Is `host` on the passthrough list?
    pub fn is_passthrough(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        self.passthrough.iter().any(|p| {
            let p = p.trim().trim_end_matches('.').to_ascii_lowercase();
            match p.strip_prefix("*.").or_else(|| p.strip_prefix('.')) {
                Some(suffix) => host == suffix || host.ends_with(&format!(".{suffix}")),
                None => host == p,
            }
        })
    }

    /// The CA directory these options use.
    pub fn ca_dir(&self) -> PathBuf {
        self.ca_dir.clone().unwrap_or_else(ca_dir)
    }
}

/// Where earwig keeps its local CA: `$EARWIG_CA_DIR`, else
/// `~/Library/Application Support/earwig/ca` on macOS
/// (`$XDG_DATA_HOME/earwig/ca` or `~/.local/share/earwig/ca` elsewhere).
pub fn ca_dir() -> PathBuf {
    if let Some(d) = std::env::var_os(CA_DIR_ENV).filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    data_dir().join("ca")
}

/// earwig's data directory: `~/Library/Application Support/earwig` on
/// macOS (`$XDG_DATA_HOME/earwig` or `~/.local/share/earwig` elsewhere).
pub(crate) fn data_dir() -> PathBuf {
    // This crate's own unit tests never touch the real one.
    #[cfg(test)]
    {
        std::env::temp_dir()
            .join(format!("earwig-unit-tests-{}", std::process::id()))
            .join("earwig")
    }
    #[cfg(not(test))]
    {
        real_data_dir()
    }
}

#[cfg_attr(test, allow(dead_code))]
fn real_data_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    if cfg!(target_os = "macos") {
        return home.join("Library/Application Support/earwig");
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"))
        .join("earwig")
}

/// The CA certificate's path in `dir` (whether or not it exists yet).
pub fn ca_cert_path(dir: &Path) -> PathBuf {
    dir.join(CA_CERT_FILE)
}

/// The CA bundle's path in `dir`.
pub fn ca_bundle_path(dir: &Path) -> PathBuf {
    dir.join(CA_BUNDLE_FILE)
}

/// Delete the local CA (certificate, key, bundle, metadata) from `dir`.
/// Returns the files removed. Does not touch any trust store: if the CA
/// was trusted system-wide, remove that trust too (see
/// [`trust_instructions`]).
pub fn remove_ca(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for f in [CA_KEY_FILE, CA_CERT_FILE, CA_BUNDLE_FILE, CA_META_FILE] {
        let p = dir.join(f);
        match std::fs::remove_file(&p) {
            Ok(()) => removed.push(p),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    // The directory too, when earwig's files were all it held.
    let _ = std::fs::remove_dir(dir);
    Ok(removed)
}

/// The proxy URL for an address: `http://127.0.0.1:PORT`.
pub fn proxy_url(addr: SocketAddr) -> String {
    format!("http://{addr}")
}

/// What one proxy variable is set to (see [`ENV_SPEC`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EnvValue {
    /// The proxy's URL, `http://127.0.0.1:PORT`.
    ProxyUrl,
    /// Hosts that stay direct: [`NO_PROXY_VALUE`].
    NoProxy,
    /// The bundle: system roots plus earwig's CA.
    CaBundle,
    /// earwig's CA certificate alone.
    CaCert,
    /// A fixed value.
    Fixed(&'static str),
}

/// Hosts the proxy variables keep direct.
pub const NO_PROXY_VALUE: &str = "localhost,127.0.0.1,::1";

/// Every variable [`env_vars`] sets, in order, with what it is set to.
/// The single source for `earwig run --proxy`, `earwig proxy` and the
/// shell integration ([`shell::shell_init`]).
pub const ENV_SPEC: &[(&str, EnvValue)] = &[
    ("HTTPS_PROXY", EnvValue::ProxyUrl),
    ("https_proxy", EnvValue::ProxyUrl),
    ("HTTP_PROXY", EnvValue::ProxyUrl),
    ("http_proxy", EnvValue::ProxyUrl),
    ("ALL_PROXY", EnvValue::ProxyUrl),
    ("all_proxy", EnvValue::ProxyUrl),
    ("NO_PROXY", EnvValue::NoProxy),
    ("no_proxy", EnvValue::NoProxy),
    ("SSL_CERT_FILE", EnvValue::CaBundle),
    ("CURL_CA_BUNDLE", EnvValue::CaBundle),
    ("REQUESTS_CA_BUNDLE", EnvValue::CaBundle),
    ("AWS_CA_BUNDLE", EnvValue::CaBundle),
    ("GIT_SSL_CAINFO", EnvValue::CaBundle),
    ("PIP_CERT", EnvValue::CaBundle),
    ("CARGO_HTTP_CAINFO", EnvValue::CaBundle),
    ("GRPC_DEFAULT_SSL_ROOTS_FILE_PATH", EnvValue::CaBundle),
    ("DENO_CERT", EnvValue::CaBundle),
    ("NODE_EXTRA_CA_CERTS", EnvValue::CaCert),
    ("NODE_USE_ENV_PROXY", EnvValue::Fixed("1")),
];

/// Per-process settings that send an app's HTTP(S) through the proxy and
/// make it trust earwig's CA, without any system change.
///
/// `bundle` is the system roots plus the CA (for variables that replace
/// the root set: OpenSSL's `SSL_CERT_FILE`, curl, Python `requests`, the
/// AWS SDKs and CLI, git, pip, cargo, gRPC); `ca_cert` is the CA alone
/// (for Node's `NODE_EXTRA_CA_CERTS`, which adds to its roots).
/// `NODE_USE_ENV_PROXY=1` makes Node 24+ honour the proxy variables.
/// The list is [`ENV_SPEC`].
pub fn env_vars(addr: SocketAddr, ca_cert: &Path, bundle: &Path) -> Vec<(String, String)> {
    let url = proxy_url(addr);
    let bundle = bundle.to_string_lossy().into_owned();
    let ca = ca_cert.to_string_lossy().into_owned();
    ENV_SPEC
        .iter()
        .map(|(name, v)| {
            let value = match v {
                EnvValue::ProxyUrl => url.clone(),
                EnvValue::NoProxy => NO_PROXY_VALUE.to_string(),
                EnvValue::CaBundle => bundle.clone(),
                EnvValue::CaCert => ca.clone(),
                EnvValue::Fixed(f) => (*f).to_string(),
            };
            ((*name).to_string(), value)
        })
        .collect()
}

/// What to run, yourself, to trust earwig's CA for the whole user
/// account (and how to undo it). earwig never runs these.
pub fn trust_instructions(ca_cert: &Path, common_name: Option<&str>) -> String {
    let cert = ca_cert.display();
    let name = common_name.unwrap_or("earwig local CA");
    format!(
        "earwig does not change system trust. `earwig run --proxy -- <cmd>` needs none:\n\
         it gives only that process the CA through environment variables.\n\
         \n\
         To trust the CA for every app of your user account (for apps that\n\
         ignore those variables, e.g. ones using the macOS keychain):\n\
         \n\
         \x20 security add-trusted-cert -r trustRoot -k ~/Library/Keychains/login.keychain-db \"{cert}\"\n\
         \n\
         Warning: while it is trusted, anything holding the CA's private key\n\
         (in the same folder as the certificate, readable only by you) can\n\
         impersonate any website to this account. Remove the trust when done:\n\
         \n\
         \x20 security remove-trusted-cert \"{cert}\"\n\
         \x20 security delete-certificate -c \"{name}\" ~/Library/Keychains/login.keychain-db\n\
         \n\
         `earwig proxy ca --remove` deletes the CA files (do it after removing\n\
         the trust; a new CA is made on next use).\n"
    )
}

#[cfg(test)]
mod helper_tests {
    use super::*;

    #[test]
    fn passthrough_matching() {
        let o = ProxyOptions {
            passthrough: vec![
                "pinned.example.com".into(),
                "*.bank.test".into(),
                ".apple.com".into(),
            ],
            ..Default::default()
        };
        assert!(o.is_passthrough("pinned.example.com"));
        assert!(o.is_passthrough("PINNED.example.com."));
        assert!(!o.is_passthrough("other.example.com"));
        assert!(o.is_passthrough("bank.test") && o.is_passthrough("www.bank.test"));
        assert!(!o.is_passthrough("notbank.test"));
        assert!(o.is_passthrough("gs.apple.com"));
    }

    #[test]
    fn env_vars_point_at_the_proxy_and_the_ca_and_skip_localhost() {
        let v = env_vars(
            "127.0.0.1:18080".parse().unwrap(),
            Path::new("/ca/earwig-ca.pem"),
            Path::new("/ca/bundle.pem"),
        );
        let get = |k: &str| v.iter().find(|(n, _)| n == k).map(|(_, x)| x.as_str());
        assert_eq!(get("HTTPS_PROXY"), Some("http://127.0.0.1:18080"));
        assert_eq!(get("https_proxy"), Some("http://127.0.0.1:18080"));
        assert_eq!(get("SSL_CERT_FILE"), Some("/ca/bundle.pem"));
        assert_eq!(get("AWS_CA_BUNDLE"), Some("/ca/bundle.pem"));
        assert_eq!(get("NODE_EXTRA_CA_CERTS"), Some("/ca/earwig-ca.pem"));
        assert!(get("NO_PROXY").unwrap().contains("127.0.0.1"));
        // Never the key.
        assert!(v.iter().all(|(_, x)| !x.contains("key")));
        let t = trust_instructions(
            Path::new("/ca/earwig-ca.pem"),
            Some("earwig local CA (box)"),
        );
        assert!(t.contains("add-trusted-cert") && t.contains("remove-trusted-cert"));
        assert!(t.contains("does not change system trust"));
    }

    #[test]
    fn ca_dir_honours_the_override() {
        // Only checks the shape; the variable itself is process-global
        // and not set here.
        let o = ProxyOptions {
            ca_dir: Some("/tmp/x".into()),
            ..Default::default()
        };
        assert_eq!(o.ca_dir(), PathBuf::from("/tmp/x"));
        assert!(ca_dir().ends_with("earwig/ca"));
    }
}
