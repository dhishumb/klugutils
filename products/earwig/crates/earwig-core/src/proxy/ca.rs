//! earwig's local certificate authority: created on first use, key on
//! disk with mode 0600, leaf certificates minted per host and kept in
//! memory.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::{Datelike, Duration as Days, Utc};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SanType, date_time_ymd,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::sign::CertifiedKey;
use serde::{Deserialize, Serialize};

use super::{CA_BUNDLE_FILE, CA_CERT_FILE, CA_KEY_FILE, CA_META_FILE};

/// CA lifetime; a new one is made when it is within [`RENEW_DAYS`] of
/// expiring.
const CA_DAYS: i64 = 365 * 2;
const RENEW_DAYS: i64 = 30;
/// Leaf certificate lifetime (well under platform limits).
const LEAF_DAYS: i64 = 30;
/// Leaf certificates cached; the cache is cleared when full.
const MAX_LEAVES: usize = 1024;
/// A cached leaf unused this long is let go: a day, as everything earwig
/// keeps in memory (a shared proxy can run for days).
pub const LEAF_UNUSED: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
/// A cached leaf is made again after this long, well inside its
/// [`LEAF_DAYS`] validity, so a proxy running for weeks never hands out
/// an expired certificate.
pub const LEAF_REUSE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// A cached leaf: when it was made and last handed out.
struct Leaf {
    key: Arc<CertifiedKey>,
    made: Instant,
    used: Instant,
}

impl Leaf {
    fn keep(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.used) < LEAF_UNUSED
            && now.saturating_duration_since(self.made) < LEAF_REUSE
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Meta {
    common_name: String,
    /// `YYYY-MM-DD`.
    not_after: String,
}

/// The local CA, loaded or created.
pub struct LocalCa {
    dir: PathBuf,
    common_name: String,
    cert_der: CertificateDer<'static>,
    issuer: Issuer<'static, KeyPair>,
    leaves: Mutex<HashMap<String, Leaf>>,
    /// Created by this call (rather than loaded).
    pub created: bool,
}

impl std::fmt::Debug for LocalCa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the key.
        f.debug_struct("LocalCa")
            .field("dir", &self.dir)
            .field("common_name", &self.common_name)
            .finish_non_exhaustive()
    }
}

fn host_name() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: gethostname writes at most `len` bytes into `buf`.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return "this machine".into();
    }
    let n = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    let h = String::from_utf8_lossy(&buf[..n]).into_owned();
    let short = h.split('.').next().unwrap_or("").to_string();
    if short.is_empty() {
        "this machine".into()
    } else {
        short
    }
}

fn ymd(d: chrono::NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// rcgen's date for a calendar day (midnight UTC).
macro_rules! rc_date {
    ($d:expr) => {{
        let d: chrono::NaiveDate = $d;
        date_time_ymd(d.year(), d.month() as u8, d.day() as u8)
    }};
}

fn ca_params(common_name: &str) -> CertificateParams {
    let mut p = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, common_name);
    p.distinguished_name = dn;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    p
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let _ = fs::remove_file(path);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)?;
    f.sync_all()
}

fn write_public(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o644)
            .open(&tmp)?;
        f.write_all(data)?;
    }
    fs::rename(tmp, path)
}

/// Standard base64 (for PEM).
fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// A DER certificate as PEM.
pub(crate) fn pem_cert(der: &[u8]) -> String {
    let b = base64(der);
    let mut s = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in b.as_bytes().chunks(64) {
        s.push_str(&String::from_utf8_lossy(line));
        s.push('\n');
    }
    s.push_str("-----END CERTIFICATE-----\n");
    s
}

impl LocalCa {
    /// Load the CA from `dir`, or create one there (the directory with
    /// mode 0700, the key with 0600). A CA near its expiry, or with
    /// unreadable files, is replaced.
    pub fn load_or_create(dir: &Path) -> Result<LocalCa, String> {
        fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        if let Ok(Some(ca)) = Self::load(dir) {
            return Ok(ca);
        }
        Self::create(dir)
    }

    fn load(dir: &Path) -> Result<Option<LocalCa>, String> {
        let key_path = dir.join(CA_KEY_FILE);
        let (Ok(cert_pem), Ok(key_pem), Ok(meta)) = (
            fs::read_to_string(dir.join(CA_CERT_FILE)),
            fs::read_to_string(&key_path),
            fs::read_to_string(dir.join(CA_META_FILE)),
        ) else {
            return Ok(None);
        };
        let meta: Meta = serde_json::from_str(&meta).map_err(|e| e.to_string())?;
        let not_after = chrono::NaiveDate::parse_from_str(&meta.not_after, "%Y-%m-%d")
            .map_err(|e| e.to_string())?;
        if not_after - Utc::now().date_naive() < Days::days(RENEW_DAYS) {
            return Ok(None);
        }
        // Keep the key private even if something loosened it.
        if let Ok(m) = fs::metadata(&key_path)
            && m.permissions().mode() & 0o077 != 0
        {
            let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
        }
        let key = KeyPair::from_pem(&key_pem).map_err(|e| e.to_string())?;
        let der = cert_der_from_pem(&cert_pem).ok_or("unreadable CA certificate")?;
        let issuer = Issuer::new(ca_params(&meta.common_name), key);
        Ok(Some(LocalCa {
            dir: dir.to_path_buf(),
            common_name: meta.common_name,
            cert_der: der,
            issuer,
            leaves: Mutex::new(HashMap::new()),
            created: false,
        }))
    }

    fn create(dir: &Path) -> Result<LocalCa, String> {
        let common_name = format!("earwig local CA ({})", host_name());
        let key = KeyPair::generate().map_err(|e| e.to_string())?;
        let mut params = ca_params(&common_name);
        let today = Utc::now().date_naive();
        let not_after = today + Days::days(CA_DAYS);
        params.not_before = rc_date!(today - Days::days(1));
        params.not_after = rc_date!(not_after);
        let cert = params.self_signed(&key).map_err(|e| e.to_string())?;
        // Key first, private from the start.
        write_private(&dir.join(CA_KEY_FILE), key.serialize_pem().as_bytes())
            .map_err(|e| format!("cannot write the CA key: {e}"))?;
        write_public(&dir.join(CA_CERT_FILE), cert.pem().as_bytes())
            .map_err(|e| format!("cannot write the CA certificate: {e}"))?;
        let meta = Meta {
            common_name: common_name.clone(),
            not_after: ymd(not_after),
        };
        write_public(
            &dir.join(CA_META_FILE),
            serde_json::to_string(&meta).unwrap_or_default().as_bytes(),
        )
        .map_err(|e| e.to_string())?;
        Ok(LocalCa {
            dir: dir.to_path_buf(),
            common_name,
            cert_der: cert.der().clone(),
            issuer: Issuer::new(params, key),
            leaves: Mutex::new(HashMap::new()),
            created: true,
        })
    }

    pub fn common_name(&self) -> &str {
        &self.common_name
    }

    pub fn cert_path(&self) -> PathBuf {
        self.dir.join(CA_CERT_FILE)
    }

    pub fn bundle_path(&self) -> PathBuf {
        self.dir.join(CA_BUNDLE_FILE)
    }

    pub fn key_path(&self) -> PathBuf {
        self.dir.join(CA_KEY_FILE)
    }

    pub fn cert_der(&self) -> &CertificateDer<'static> {
        &self.cert_der
    }

    /// Write the bundle: `roots` (DER) plus the CA, as PEM.
    pub fn write_bundle(&self, roots: &[CertificateDer<'_>]) -> Result<PathBuf, String> {
        let mut s = String::new();
        for r in roots {
            s.push_str(&pem_cert(r));
        }
        s.push_str(&pem_cert(&self.cert_der));
        let p = self.bundle_path();
        write_public(&p, s.as_bytes()).map_err(|e| e.to_string())?;
        Ok(p)
    }

    /// A certificate for `host` (a DNS name or an IP address), signed by
    /// the CA; cached.
    pub fn leaf(&self, host: &str) -> Result<Arc<CertifiedKey>, String> {
        self.leaf_at(host, Instant::now())
    }

    /// [`Self::leaf`] at `now` (tests move the clock).
    fn leaf_at(&self, host: &str, now: Instant) -> Result<Arc<CertifiedKey>, String> {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let mut cache = self.leaves.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(l) = cache.get_mut(&host) {
            if l.keep(now) {
                l.used = now;
                return Ok(Arc::clone(&l.key));
            }
            cache.remove(&host);
        }
        let key = KeyPair::generate().map_err(|e| e.to_string())?;
        let mut params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, host.as_str());
        params.distinguished_name = dn;
        params.subject_alt_names = vec![match host.parse::<std::net::IpAddr>() {
            Ok(ip) => SanType::IpAddress(ip),
            Err(_) => SanType::DnsName(host.clone().try_into().map_err(|e| format!("{e}"))?),
        }];
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;
        let today = Utc::now().date_naive();
        params.not_before = rc_date!(today - Days::days(1));
        params.not_after = rc_date!(today + Days::days(LEAF_DAYS));
        let cert = params
            .signed_by(&key, &self.issuer)
            .map_err(|e| e.to_string())?;
        let signer = rustls::crypto::ring::sign::any_supported_type(&PrivateKeyDer::Pkcs8(
            PrivatePkcs8KeyDer::from(key.serialize_der()),
        ))
        .map_err(|e| e.to_string())?;
        let ck = Arc::new(CertifiedKey::new(
            vec![cert.der().clone(), self.cert_der.clone()],
            signer,
        ));
        if cache.len() >= MAX_LEAVES {
            cache.retain(|_, l| l.keep(now));
        }
        if cache.len() >= MAX_LEAVES {
            cache.clear();
        }
        cache.insert(
            host,
            Leaf {
                key: Arc::clone(&ck),
                made: now,
                used: now,
            },
        );
        Ok(ck)
    }

    /// Lets go of the leaves unused for [`LEAF_UNUSED`] or older than
    /// [`LEAF_REUSE`]; the proxy calls it now and then, so an idle proxy
    /// holds none after a day. Returns how many are left.
    pub fn forget_unused(&self) -> usize {
        self.forget_unused_at(Instant::now())
    }

    fn forget_unused_at(&self, now: Instant) -> usize {
        let mut cache = self.leaves.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|_, l| l.keep(now));
        if cache.is_empty() {
            cache.shrink_to_fit();
        }
        cache.len()
    }

    /// Leaf certificates cached.
    pub fn cached_leaves(&self) -> usize {
        self.leaves.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

/// The first certificate of a PEM file.
pub(crate) fn cert_der_from_pem(pem: &str) -> Option<CertificateDer<'static>> {
    let start = pem.find("-----BEGIN CERTIFICATE-----")? + "-----BEGIN CERTIFICATE-----".len();
    let end = pem[start..].find("-----END CERTIFICATE-----")? + start;
    let b64: String = pem[start..end]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    from_base64(&b64).map(CertificateDer::from)
}

fn from_base64(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let s = s.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for c in s.chunks(4) {
        let mut n = 0u32;
        for (i, b) in c.iter().enumerate() {
            n |= val(*b)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if c.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if c.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for n in 0..50usize {
            let d: Vec<u8> = (0..n as u8).map(|x| x.wrapping_mul(37)).collect();
            assert_eq!(from_base64(&base64(&d)).unwrap(), d);
        }
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
    }
}

#[cfg(test)]
mod leaf_tests {
    use super::*;

    #[test]
    fn leaves_go_after_a_day_unused_and_are_remade_within_their_validity() {
        let dir = std::env::temp_dir().join(format!(
            "earwig-ca-leaves-{}-{}",
            std::process::id(),
            crate::model::now_ms()
        ));
        let ca = LocalCa::load_or_create(&dir).unwrap();
        let t0 = Instant::now();
        let a = ca.leaf_at("a.example", t0).unwrap();
        let b = ca.leaf_at("b.example", t0).unwrap();
        // Used within the day: the same leaf.
        let hour = std::time::Duration::from_secs(3600);
        assert!(Arc::ptr_eq(
            &a,
            &ca.leaf_at("a.example", t0 + hour).unwrap()
        ));
        assert_eq!(ca.forget_unused_at(t0 + hour), 2);
        // b unused for a day goes; a, used an hour in, stays.
        assert_eq!(ca.forget_unused_at(t0 + LEAF_UNUSED + hour / 2), 1);
        assert_eq!(ca.cached_leaves(), 1);
        // A day after a's last use: none held.
        assert_eq!(ca.forget_unused_at(t0 + LEAF_UNUSED + hour * 2), 0);
        let b2 = ca
            .leaf_at("b.example", t0 + LEAF_UNUSED + hour * 2)
            .unwrap();
        assert!(!Arc::ptr_eq(&b, &b2));
        // Used every hour, still remade after LEAF_REUSE (inside its
        // 30-day validity).
        let mut t = t0;
        let c = ca.leaf_at("c.example", t).unwrap();
        let mut last = Arc::clone(&c);
        while t < t0 + LEAF_REUSE {
            t += hour * 12;
            last = ca.leaf_at("c.example", t).unwrap();
        }
        assert!(!Arc::ptr_eq(&c, &last));
        assert!(LEAF_REUSE < std::time::Duration::from_secs(LEAF_DAYS as u64 * 86_400));
        let _ = fs::remove_dir_all(&dir);
    }
}
