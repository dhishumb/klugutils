//! Session cookies across restarts. Chromium drops cookies without an expiry at quit; CEF
//! can keep them (`persist_session_cookies`), but only for the whole profile. Ermine keeps
//! them for `auth.cookies.persist_session` (URL patterns: the identity provider and the
//! sites whose sign-in should survive a restart) and deletes the rest at quit and at
//! startup, so a stray site never gains a permanent session.
//!
//! The retention sweep (`sweep`, for `content.retention.*`) is another pass over the
//! store: `ermine_core::retention::Sweep` decides each cookie, and the pass reports what
//! it deleted per site and when the next surviving cookie expires.

use cef::*;
use ermine_core::retention::{Sweep, Verdict};
use ermine_core::urlmatch::UrlPattern;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock};

static PATTERNS: RwLock<Vec<UrlPattern>> = RwLock::new(Vec::new());

pub fn configure(patterns: Vec<UrlPattern>) {
    *PATTERNS.write().unwrap() = patterns;
}

/// Whether session cookies for `domain` (a cookie domain, maybe with a leading dot) may stay.
pub fn allowed(domain: &str) -> bool {
    let host = domain.trim_start_matches('.');
    let patterns = PATTERNS.read().unwrap();
    for scheme in ["https", "http"] {
        if let Ok(url) = url::Url::parse(&format!("{scheme}://{host}/"))
            && patterns.iter().any(|p| p.matches(&url))
        {
            return true;
        }
    }
    false
}

wrap_cookie_visitor! {
    struct SessionCookiePruner;

    impl CookieVisitor {
        fn visit(
            &self,
            cookie: Option<&Cookie>,
            _count: ::std::os::raw::c_int,
            _total: ::std::os::raw::c_int,
            delete_cookie: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            if let Some(c) = cookie
                && c.has_expires == 0
            {
                let domain = c.domain.to_string();
                if !allowed(&domain) {
                    tracing::debug!("cookies: dropping session cookie {} for {domain}", c.name);
                    if let Some(d) = delete_cookie {
                        *d = 1;
                    }
                }
            }
            1
        }
    }
}

/// Delete the session cookies no pattern covers (runs on CEF's IO thread).
pub fn prune() {
    let Some(manager) = cookie_manager_get_global_manager(None) else {
        return;
    };
    manager.visit_all_cookies(Some(&mut SessionCookiePruner::new()));
    manager.flush_store(None);
}

/// The site (registrable domain, eTLD+1) of a host or cookie domain: `example.co.uk` for
/// `.mail.example.co.uk`, from the public-suffix list the adblock engine carries. An IP
/// address or a single-label host (`localhost`) is its own site.
pub fn site_of(host: &str) -> String {
    let host = host
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.starts_with('[') || host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {
        return host;
    }
    match adblock::url_parser::parse_url(&format!("https://{host}/")) {
        Some(u) if !u.domain().is_empty() => u.domain().to_string(),
        _ => host,
    }
}

/// What a retention sweep did.
#[derive(Debug, Default)]
pub struct SweepReport {
    /// Cookies deleted, by site.
    pub deleted: BTreeMap<String, usize>,
    /// The earliest time (Unix ms) a cookie left alone expires by age.
    pub next: Option<i64>,
    /// The store could not be visited (no cookie manager yet).
    pub failed: bool,
}

/// Who hears a sweep's report.
type SweepDone = Box<dyn FnOnce(SweepReport) + Send>;

/// Collects the report while CEF visits; sends it once the visitor is released.
struct SweepState {
    sweep: Sweep,
    report: Mutex<SweepReport>,
    done: Mutex<Option<SweepDone>>,
}

impl Drop for SweepState {
    fn drop(&mut self) {
        let report = std::mem::take(&mut *self.report.lock().unwrap());
        if let Some(done) = self.done.lock().unwrap().take() {
            done(report);
        }
    }
}

wrap_cookie_visitor! {
    struct RetentionSweeper {
        state: Arc<SweepState>,
    }

    impl CookieVisitor {
        fn visit(
            &self,
            cookie: Option<&Cookie>,
            _count: ::std::os::raw::c_int,
            _total: ::std::os::raw::c_int,
            delete_cookie: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let Some(c) = cookie else {
                return 1;
            };
            let domain = c.domain.to_string();
            let site = site_of(&domain);
            let last_access = unix_ms(c.last_access.val);
            let mut report = self.state.report.lock().unwrap();
            match self.state.sweep.cookie(&domain, &site, last_access) {
                Verdict::Keep => {}
                Verdict::Later(at) => report.next = Some(report.next.map_or(at, |n| n.min(at))),
                Verdict::Delete => {
                    tracing::debug!("retention: deleting cookie {} for {domain}", c.name);
                    if let Some(d) = delete_cookie {
                        *d = 1;
                    }
                    *report.deleted.entry(site).or_default() += 1;
                }
            }
            1
        }
    }
}

/// CEF's `cef_basetime_t` (microseconds since 1601-01-01 UTC) as Unix milliseconds.
fn unix_ms(basetime_us: i64) -> i64 {
    const WINDOWS_TO_UNIX_MS: i64 = 11_644_473_600_000;
    basetime_us / 1000 - WINDOWS_TO_UNIX_MS
}

/// Visit the default profile's cookies (a private window's request context keeps its own)
/// and delete what `sweep` says. CEF visits asynchronously on its UI thread; `done` gets
/// the report when the pass is over (also when there were no cookies at all).
pub fn sweep(sweep: Sweep, done: impl FnOnce(SweepReport) + Send + 'static) {
    let state = Arc::new(SweepState {
        sweep,
        report: Mutex::new(SweepReport::default()),
        done: Mutex::new(Some(Box::new(done))),
    });
    let Some(manager) = cookie_manager_get_global_manager(None) else {
        state.report.lock().unwrap().failed = true;
        return;
    };
    let mut visitor = RetentionSweeper::new(state.clone());
    if manager.visit_all_cookies(Some(&mut visitor)) == 0 {
        state.report.lock().unwrap().failed = true;
    }
    drop(visitor);
    drop(state);
    manager.flush_store(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains() {
        configure(vec![
            UrlPattern::parse("*://*.okta.com/*").unwrap(),
            UrlPattern::parse("https://jira.example.com/*").unwrap(),
        ]);
        assert!(allowed(".okta.com"));
        assert!(allowed("corp.okta.com"));
        assert!(allowed("jira.example.com"));
        assert!(!allowed(".example.com"));
        assert!(!allowed("news.ycombinator.com"));
        configure(Vec::new());
        assert!(!allowed("corp.okta.com"));
    }

    #[test]
    fn sites() {
        assert_eq!(site_of("mail.example.com"), "example.com");
        assert_eq!(site_of(".example.com"), "example.com");
        assert_eq!(site_of("a.b.example.co.uk"), "example.co.uk");
        assert_eq!(site_of("user.github.io"), "user.github.io");
        assert_eq!(site_of("127.0.0.1"), "127.0.0.1");
        assert_eq!(site_of("[::1]"), "[::1]");
        assert_eq!(site_of("localhost"), "localhost");
        assert_eq!(site_of("Login.MicrosoftOnline.com"), "microsoftonline.com");
    }

    #[test]
    fn basetime() {
        // 2024-01-01T00:00:00Z.
        assert_eq!(unix_ms(13_348_540_800_000_000), 1_704_067_200_000);
    }
}
