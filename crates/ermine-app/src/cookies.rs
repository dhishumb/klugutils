//! Session cookies across restarts. Chromium drops cookies without an expiry at quit; CEF
//! can keep them (`persist_session_cookies`), but only for the whole profile. Ermine keeps
//! them for `content.cookies.persist_session` (URL patterns: the identity provider and the
//! sites whose sign-in should survive a restart) and deletes the rest at quit and at
//! startup, so a stray site never gains a permanent session.

use cef::*;
use ermine_core::urlmatch::UrlPattern;
use std::sync::RwLock;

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
}
