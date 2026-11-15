//! Entra ID (Microsoft) device sign-in. On macOS the Enterprise SSO extension (installed
//! by MDM with Company Portal) hands out the device's sign-in cookies through
//! AuthenticationServices; a navigation to an Entra authority host asks it for them
//! (`get_sso_cookies`, Firefox's flow) and attaches the returned headers to the request,
//! which is what makes the sign-in count as "this managed device". `ermine://sso` shows
//! what happened on every attempt, for the user and for IT (the extension only answers
//! apps on its allowlist: the bundle id is `com.dhishumb.ermine`).

use std::collections::VecDeque;
use std::sync::{Mutex, RwLock};

#[derive(Debug, Clone)]
pub struct Attempt {
    pub when: i64,
    pub host: String,
    pub outcome: String,
    pub headers: Vec<String>,
}

struct Config {
    enabled: bool,
    authorities: Vec<String>,
}

static CONFIG: RwLock<Config> = RwLock::new(Config {
    enabled: false,
    authorities: Vec::new(),
});
static ATTEMPTS: Mutex<VecDeque<Attempt>> = Mutex::new(VecDeque::new());

pub fn sync(config: &ermine_core::config::Config) {
    *CONFIG.write().unwrap() = Config {
        enabled: config.get_bool("auth.entra.enabled"),
        authorities: config
            .get_str_list("auth.entra.authorities")
            .iter()
            .map(|h| h.to_ascii_lowercase())
            .collect(),
    };
}

pub fn enabled() -> bool {
    CONFIG.read().unwrap().enabled
}

pub fn authorities() -> Vec<String> {
    CONFIG.read().unwrap().authorities.clone()
}

/// Whether a navigation to `url` should ask the SSO extension first (any thread): an
/// https URL whose host is one of the configured authorities, exactly.
pub fn wants(url: &url::Url) -> bool {
    supported() && wanted(&CONFIG.read().unwrap(), url)
}

fn wanted(c: &Config, url: &url::Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    c.enabled && url.scheme() == "https" && c.authorities.iter().any(|a| &host == a)
}

/// `ERMINE_TEST_ENTRA_AUTHORITY=host`: https navigations to `host` get a fixed
/// `x-ms-RefreshTokenCredential: ermine-test` header without asking any extension, so
/// `tools/testserver` can show where the sign-in headers go (also on Linux).
pub fn test_headers(url: &url::Url) -> Option<Vec<(String, String)>> {
    static HOST: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let host = HOST.get_or_init(|| std::env::var("ERMINE_TEST_ENTRA_AUTHORITY").ok());
    let host = host.as_deref()?;
    (url.scheme() == "https" && url.host_str() == Some(host)).then(|| {
        vec![(
            "x-ms-RefreshTokenCredential".to_string(),
            "ermine-test".to_string(),
        )]
    })
}

/// Lower-case names of the headers the extension handed out this run. Chromium keeps a
/// request's headers across redirects, so a navigation that left an authority would
/// carry them on to the next host; `strip_sso_headers` removes them there.
static INJECTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
static ANY_INJECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Remember the names of headers just attached to a request to an authority.
pub fn note_injected(headers: &[(String, String)]) {
    if headers.is_empty() {
        return;
    }
    let mut names = INJECTED.lock().unwrap();
    for (name, _) in headers {
        let name = name.to_ascii_lowercase();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    ANY_INJECTED.store(true, std::sync::atomic::Ordering::Release);
}

/// The SSO header names to keep away from other hosts; empty (and lock-free) until the
/// extension has handed out any.
pub fn injected() -> Vec<String> {
    if !ANY_INJECTED.load(std::sync::atomic::Ordering::Acquire) {
        return Vec::new();
    }
    INJECTED.lock().unwrap().clone()
}

/// `headers` without the SSO ones (names compared without case), or None when there was
/// nothing to remove.
pub fn strip_sso_headers(
    headers: &[(String, Vec<String>)],
    injected: &[String],
) -> Option<Vec<(String, Vec<String>)>> {
    let sso = |name: &str| injected.iter().any(|i| i.eq_ignore_ascii_case(name));
    if !headers.iter().any(|(n, _)| sso(n)) {
        return None;
    }
    Some(headers.iter().filter(|(n, _)| !sso(n)).cloned().collect())
}

pub fn attempts() -> Vec<Attempt> {
    ATTEMPTS.lock().unwrap().iter().cloned().collect()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // the Linux stub records nothing
fn record(host: &str, outcome: String, headers: Vec<String>) {
    tracing::info!(
        "entra: {host}: {outcome}{}",
        if headers.is_empty() {
            String::new()
        } else {
            format!(" [{}]", headers.join(", "))
        }
    );
    let mut a = ATTEMPTS.lock().unwrap();
    a.push_front(Attempt {
        when: crate::history::now(),
        host: host.to_string(),
        outcome,
        headers,
    });
    a.truncate(30);
}

/// The headers the extension handed back for an `sso_url` (`sso_cookies` JSON:
/// `{"prt_headers": [{"header": name, "value": v}, ...], "device_headers": [...]}`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn parse_sso_cookies(json: &str) -> Result<Vec<(String, String)>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for list in ["prt_headers", "device_headers"] {
        if let Some(items) = v.get(list).and_then(|l| l.as_array()) {
            for item in items {
                let name = item
                    .get("header")
                    .or_else(|| item.get("name"))
                    .and_then(|h| h.as_str());
                let value = item.get("value").and_then(|h| h.as_str());
                if let (Some(n), Some(val)) = (name, value)
                    && !n.is_empty()
                {
                    out.push((n.to_string(), val.to_string()));
                }
            }
        }
    }
    Ok(out)
}

pub const fn supported() -> bool {
    cfg!(target_os = "macos")
}

/// Result of asking the extension: the headers to add (possibly none).
pub type Done = Box<dyn FnOnce(Vec<(String, String)>) + Send>;

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{
        AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    };
    use objc2_authentication_services::{
        ASAuthorization, ASAuthorizationController, ASAuthorizationControllerDelegate,
        ASAuthorizationRequest, ASAuthorizationSingleSignOnCredential,
        ASAuthorizationSingleSignOnProvider,
    };
    use objc2_foundation::{NSArray, NSError, NSHTTPURLResponse, NSString, NSURL, NSURLQueryItem};
    use std::cell::RefCell;
    use std::sync::Arc;

    type Pending = Arc<Mutex<Option<(String, Done)>>>;

    struct DelegateIvars {
        pending: Pending,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "ErmineSsoDelegate"]
        #[ivars = DelegateIvars]
        struct SsoDelegate;

        unsafe impl NSObjectProtocol for SsoDelegate {}

        unsafe impl ASAuthorizationControllerDelegate for SsoDelegate {
            #[unsafe(method(authorizationController:didCompleteWithAuthorization:))]
            unsafe fn did_complete(&self, _c: &ASAuthorizationController, auth: &ASAuthorization) {
                let Some((host, done)) = self.ivars().pending.lock().unwrap().take() else {
                    return;
                };
                let headers = unsafe { headers_from(auth) };
                match headers {
                    Ok(h) => {
                        let names: Vec<String> = h.iter().map(|(n, _)| n.clone()).collect();
                        record(
                            &host,
                            if h.is_empty() {
                                "extension answered with no headers".into()
                            } else {
                                "headers attached".into()
                            },
                            names,
                        );
                        done(h);
                    }
                    Err(e) => {
                        record(&host, format!("extension answered but: {e}"), Vec::new());
                        done(Vec::new());
                    }
                }
                finish_controller(self);
            }

            #[unsafe(method(authorizationController:didCompleteWithError:))]
            unsafe fn did_fail(&self, _c: &ASAuthorizationController, error: &NSError) {
                let Some((host, done)) = self.ivars().pending.lock().unwrap().take() else {
                    return;
                };
                let text = format!(
                    "{} (code {}, {})",
                    error.localizedDescription(),
                    error.code(),
                    error.domain()
                );
                record(&host, format!("extension error: {text}"), Vec::new());
                done(Vec::new());
                finish_controller(self);
            }
        }
    );

    impl SsoDelegate {
        fn new(mtm: MainThreadMarker, pending: Pending) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(DelegateIvars { pending });
            unsafe { msg_send![super(this), init] }
        }
    }

    thread_local! {
        /// Live requests: the controller holds its delegate weakly, so both are kept here
        /// until the delegate fires.
        static LIVE: RefCell<Vec<(Retained<SsoDelegate>, Retained<ASAuthorizationController>)>> = const { RefCell::new(Vec::new()) };
    }

    fn finish_controller(delegate: &SsoDelegate) {
        LIVE.with(|l| {
            l.borrow_mut()
                .retain(|(d, _)| !std::ptr::eq(&**d, delegate))
        });
    }

    unsafe fn headers_from(auth: &ASAuthorization) -> Result<Vec<(String, String)>, String> {
        let credential: Retained<
            ProtocolObject<dyn objc2_authentication_services::ASAuthorizationCredential>,
        > = unsafe { auth.credential() };
        let sso = credential
            .downcast::<ASAuthorizationSingleSignOnCredential>()
            .map_err(|_| "credential is not a single sign-on credential")?;
        let response: Retained<NSHTTPURLResponse> =
            unsafe { sso.authenticatedResponse() }.ok_or("no authenticated response")?;
        let fields = response.allHeaderFields();
        let keys = fields.allKeys();
        for key in keys.iter() {
            let name = key
                .downcast_ref::<NSString>()
                .map(|k| k.to_string())
                .unwrap_or_default();
            if name.eq_ignore_ascii_case("sso_cookies") {
                let value = fields
                    .objectForKey(&key)
                    .and_then(|v| v.downcast::<NSString>().ok())
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                return parse_sso_cookies(&value);
            }
        }
        Err("response carries no sso_cookies header".into())
    }

    /// Whether an SSO extension is registered for `host` (main thread).
    pub fn can_perform(host: &str) -> bool {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(&format!("https://{host}/")))
        else {
            return false;
        };
        let provider = unsafe {
            ASAuthorizationSingleSignOnProvider::authorizationProviderWithIdentityProviderURL(&url)
        };
        unsafe { provider.canPerformAuthorization() }
    }

    /// Ask the extension for the sign-in cookies of `url` (main thread); `done` runs once,
    /// with the headers or empty, from the delegate or after a timeout.
    pub fn fetch(url: String, done: Done) {
        let Some(mtm) = MainThreadMarker::new() else {
            done(Vec::new());
            return;
        };
        let host = url::Url::parse(&url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let Some(idp) = NSURL::URLWithString(&NSString::from_str(&format!("https://{host}/")))
        else {
            record(&host, "bad URL".into(), Vec::new());
            done(Vec::new());
            return;
        };
        let provider = unsafe {
            ASAuthorizationSingleSignOnProvider::authorizationProviderWithIdentityProviderURL(&idp)
        };
        let can = unsafe { provider.canPerformAuthorization() };
        tracing::info!("entra: {host}: canPerformAuthorization = {can}");
        if !can {
            record(&host, "no SSO extension registered for this host (Company Portal / MDM profile missing, or Ermine not on its allowlist)".into(), Vec::new());
            done(Vec::new());
            return;
        }
        let request = unsafe { provider.createRequest() };
        let item = |n: &str, v: &str| {
            NSURLQueryItem::queryItemWithName_value(
                &NSString::from_str(n),
                Some(&NSString::from_str(v)),
            )
        };
        let options = NSArray::from_retained_slice(&[
            item("sso_url", &url),
            item("types_of_header", "0"),
            item("msg_protocol_ver", "4"),
        ]);
        unsafe {
            request.setAuthorizationOptions(&options);
            request.setRequestedOperation(&NSString::from_str("get_sso_cookies"));
            request.setUserInterfaceEnabled(false);
        }
        let pending: Pending = Arc::new(Mutex::new(Some((host.clone(), done))));
        let delegate = SsoDelegate::new(mtm, pending.clone());
        let base: Retained<ASAuthorizationRequest> =
            Retained::into_super(Retained::into_super(request));
        let requests = NSArray::from_retained_slice(&[base]);
        let controller = unsafe {
            ASAuthorizationController::initWithAuthorizationRequests(
                ASAuthorizationController::alloc(),
                &requests,
            )
        };
        unsafe {
            controller.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            controller.performRequests();
        }
        LIVE.with(|l| l.borrow_mut().push((delegate, controller)));
        // The navigation must not hang on a silent extension.
        let timeout = pending.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            // Finish on the main thread, where the request and callback belong.
            crate::shell::call_on_main(move |_s| {
                if let Some((host, done)) = timeout.lock().unwrap().take() {
                    record(
                        &host,
                        "extension did not answer within 5 s".into(),
                        Vec::new(),
                    );
                    done(Vec::new());
                }
            });
        });
    }
}

#[cfg(target_os = "macos")]
pub use platform::{can_perform, fetch};

#[cfg(not(target_os = "macos"))]
pub fn can_perform(_host: &str) -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
pub fn fetch(_url: String, done: Done) {
    done(Vec::new());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorities_only_over_https() {
        let c = Config {
            enabled: true,
            authorities: vec!["login.microsoftonline.com".into()],
        };
        let w = |u: &str| wanted(&c, &url::Url::parse(u).unwrap());
        assert!(w("https://login.microsoftonline.com/common/oauth2"));
        assert!(w("https://LOGIN.microsoftonline.com/"));
        assert!(
            !w("http://login.microsoftonline.com/"),
            "never in the clear"
        );
        assert!(!w("https://login.microsoftonline.com.evil.example/"));
        assert!(!w("https://evil.example/login.microsoftonline.com"));
        assert!(!w("https://login.microsoftonline.com@evil.example/"));
        assert!(!w("https://sub.login.microsoftonline.com/"));
        let off = Config {
            enabled: false,
            ..c
        };
        assert!(!wanted(
            &off,
            &url::Url::parse("https://login.microsoftonline.com/").unwrap()
        ));
    }

    #[test]
    fn sso_headers_do_not_follow_redirects() {
        let injected = vec![
            "x-ms-refreshtokencredential".to_string(),
            "x-ms-devicecredential".to_string(),
        ];
        let h = |n: &str, v: &str| (n.to_string(), vec![v.to_string()]);
        let headers = vec![
            h("Accept", "text/html"),
            h("x-ms-RefreshTokenCredential", "prt"),
            h("X-MS-DEVICECREDENTIAL", "dev"),
            h("User-Agent", "ermine"),
        ];
        assert_eq!(
            strip_sso_headers(&headers, &injected),
            Some(vec![h("Accept", "text/html"), h("User-Agent", "ermine")])
        );
        assert_eq!(strip_sso_headers(&[h("Accept", "x")], &injected), None);
        assert_eq!(strip_sso_headers(&headers, &[]), None);
    }

    #[test]
    fn sso_cookies() {
        let h = parse_sso_cookies(
            r#"{"prt_headers":[{"header":"x-ms-RefreshTokenCredential","value":"abc"}],"device_headers":[{"name":"x-ms-DeviceCredential","value":"def"},{"header":"","value":"x"}]}"#,
        )
        .unwrap();
        assert_eq!(
            h,
            vec![
                ("x-ms-RefreshTokenCredential".into(), "abc".into()),
                ("x-ms-DeviceCredential".into(), "def".into())
            ]
        );
        assert!(parse_sso_cookies("{}").unwrap().is_empty());
        assert!(parse_sso_cookies("nope").is_err());
    }

    #[test]
    fn config() {
        let mut c = ermine_core::config::Config::new();
        c.load_toml(
            "[auth.entra]\nenabled = true\nauthorities = [\"Login.microsoftonline.com\"]\n",
            ermine_core::config::Scope::File,
        )
        .unwrap();
        sync(&c);
        let u = |s: &str| url::Url::parse(s).unwrap();
        assert_eq!(wants(&u("https://login.microsoftonline.com/")), supported());
        assert!(!wants(&u("https://example.com/")));
        c.load_toml(
            "[auth.entra]\nenabled = false\n",
            ermine_core::config::Scope::Auto,
        )
        .unwrap();
        sync(&c);
        assert!(!wants(&u("https://login.microsoftonline.com/")));
    }
}
