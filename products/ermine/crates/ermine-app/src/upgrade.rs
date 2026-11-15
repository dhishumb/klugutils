//! `content.https_upgrade`. Chromium's HTTPS-Upgrades does the work (on by default in
//! CEF too, `HttpsUpgradesInterceptor`): a top-level `http://` navigation goes out as
//! `https://` first, and a failed connection, a TLS error, a redirect back to http or no
//! answer within 3 s loads the `http://` page instead and allowlists the host. Its
//! exemptions are the ones Ermine wants: localhost and loopback, non-unique names
//! (private, link-local and shared addresses, `*.local`, `*.internal`, `*.lan`, any name
//! without a public suffix), single-label names, and ports other than 80.
//! `site_settings::prefs` maps the setting onto its preferences.
//!
//! What this module adds: CEF hands a certificate error to `on_certificate_error` before
//! Chromium's own handling, so an upgraded navigation to a host with a bad certificate
//! reached Ermine's "Load anyway?" prompt instead of falling back. Chromium serves its
//! upgrade as an artificial redirect before CEF's resource handler sees the request, so a
//! main-frame navigation that started as `http://HOST` and whose `http://` request never
//! reached `on_before_resource_load` is one Chromium upgraded; its certificate error is
//! refused, and Chromium falls back to http. A server's own http-to-https redirect
//! (whose http request did go out) keeps the prompt.

use std::collections::HashMap;
use std::sync::Mutex;

struct Start {
    host: String,
    /// The `http://` request went out (not upgraded, or the fallback).
    sent_http: bool,
}

/// The current main-frame navigation of each browser that started as `http://`.
static STARTS: Mutex<Option<HashMap<i32, Start>>> = Mutex::new(None);

fn http_host(url: &str) -> Option<String> {
    if !url.starts_with("http://") {
        return None;
    }
    url::Url::parse(url).ok()?.host_str().map(str::to_string)
}

/// A main-frame navigation starts (`on_before_browse`, not a redirect).
pub fn navigation_start(browser: i32, url: &str) {
    let host = http_host(url);
    if let Ok(mut g) = STARTS.lock() {
        let map = g.get_or_insert_with(HashMap::new);
        match host {
            Some(host) => {
                map.insert(
                    browser,
                    Start {
                        host,
                        sent_http: false,
                    },
                );
            }
            None => {
                map.remove(&browser);
            }
        }
    }
}

/// A main-frame `http://` request goes out (`on_before_resource_load`, IO thread).
pub fn http_request(browser: i32, url: &str) {
    let Some(host) = http_host(url) else { return };
    if let Ok(mut g) = STARTS.lock()
        && let Some(start) = g.as_mut().and_then(|m| m.get_mut(&browser))
        && start.host == host
    {
        start.sent_http = true;
    }
}

/// Whether a certificate error for `url` belongs to a navigation Chromium upgraded.
pub fn upgraded(browser: i32, url: &str) -> bool {
    let Some(host) = url
        .strip_prefix("https://")
        .and_then(|_| url::Url::parse(url).ok())
        .and_then(|u| u.host_str().map(str::to_string))
    else {
        return false;
    };
    STARTS.lock().is_ok_and(|g| {
        g.as_ref()
            .and_then(|m| m.get(&browser))
            .is_some_and(|s| s.host == host && !s.sent_http)
    })
}

/// The browser closed.
pub fn forget(browser: i32) {
    if let Ok(mut g) = STARTS.lock()
        && let Some(m) = g.as_mut()
    {
        m.remove(&browser);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgraded_only_without_an_http_request() {
        navigation_start(9001, "http://example.com/a");
        assert!(upgraded(9001, "https://example.com/a"));
        assert!(!upgraded(9001, "https://other.example/"));
        assert!(!upgraded(9002, "https://example.com/a"));
        // The http request went out: a server redirect to https, or Chromium's fallback.
        http_request(9001, "http://example.com/a");
        assert!(!upgraded(9001, "https://example.com/a"));
        navigation_start(9001, "https://example.com/");
        assert!(!upgraded(9001, "https://example.com/"));
        navigation_start(9001, "http://example.com/");
        forget(9001);
        assert!(!upgraded(9001, "https://example.com/"));
    }
}
