//! Fetching a URL through Chromium's network stack (CEF `URLRequest`), for the block lists.
//! No separate HTTP client: proxies, certificates and the corporate SSO plumbing of
//! milestone 4 then apply to these downloads too. Main thread only; the completion closure
//! runs on the main thread.

use cef::*;
use std::cell::RefCell;
use std::rc::Rc;

type Done = Box<dyn FnOnce(Result<Vec<u8>, String>)>;

struct Pending {
    data: Vec<u8>,
    done: Option<Done>,
}

thread_local! {
    /// Live requests, kept so the `Urlrequest` object is not dropped before completion.
    static REQUESTS: RefCell<Vec<Urlrequest>> = const { RefCell::new(Vec::new()) };
}

/// Requests in flight (`ermine://version`).
pub fn in_flight() -> usize {
    REQUESTS.with(|v| v.borrow().len())
}

/// A list from the network must come over https: one fetched in the clear (or redirected
/// to plain http) could be swapped on the way, unblocking trackers or blocking sites.
/// Local lists (`file://`, an absolute path, `~/`) are read directly and never get here.
fn remote_allowed(url: &str) -> Result<(), String> {
    match ermine_core::markdown::url_scheme(url).as_deref() {
        Some("https") => Ok(()),
        _ => Err(format!(
            "{url}: refused, block lists are fetched over https only \
             (or give a local file: file:///path, /path, ~/path)"
        )),
    }
}

/// GET `url` (https only, `remote_allowed`); `done` gets the body, or an error with the
/// CEF error code / HTTP status. `file://` paths are read directly.
pub fn fetch(url: &str, done: Done) {
    if let Some(path) = url.strip_prefix("file://") {
        let path = crate::process::expand_user(path);
        done(std::fs::read(&path).map_err(|e| format!("{path}: {e}")));
        return;
    }
    if let Some(path) = url
        .strip_prefix('/')
        .map(|_| url)
        .or_else(|| url.strip_prefix("~/").map(|_| url))
    {
        let path = crate::process::expand_user(path);
        done(std::fs::read(&path).map_err(|e| format!("{path}: {e}")));
        return;
    }
    if let Err(e) = remote_allowed(url) {
        return done(Err(e));
    }
    let Some(request) = request_create() else {
        return done(Err("cannot create request".into()));
    };
    request.set_url(Some(&CefString::from(url)));
    request.set_method(Some(&CefString::from("GET")));
    request.set_flags(sys::cef_urlrequest_flags_t::UR_FLAG_NO_RETRY_ON_5XX.0 as i32);
    let pending = Rc::new(RefCell::new(Pending {
        data: Vec::new(),
        done: Some(done),
    }));
    let mut client = FetchClient::new(pending.clone(), url.to_string());
    let mut request = request;
    match urlrequest_create(Some(&mut request), Some(&mut client), None) {
        Some(r) => REQUESTS.with(|v| v.borrow_mut().push(r)),
        None => {
            if let Some(done) = pending.borrow_mut().done.take() {
                done(Err("cannot start request".into()));
            }
        }
    }
}

wrap_urlrequest_client! {
    struct FetchClient {
        pending: Rc<RefCell<Pending>>,
        url: String,
    }

    impl UrlrequestClient {
        fn on_download_data(
            &self,
            _request: Option<&mut Urlrequest>,
            data: *const u8,
            data_length: usize,
        ) {
            if data.is_null() || data_length == 0 {
                return;
            }
            // SAFETY: CEF hands a valid buffer of `data_length` bytes for the call's duration.
            let bytes = unsafe { std::slice::from_raw_parts(data, data_length) };
            self.pending.borrow_mut().data.extend_from_slice(bytes);
        }

        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            let Some(request) = request else { return };
            let status = request.request_status();
            let http = request.response().map(|r| r.status()).unwrap_or(0);
            // Where a redirect chain ended: it must still be https.
            let landed = request
                .response()
                .map(|r| CefString::from(&r.url()).to_string())
                .unwrap_or_default();
            let result = if status == UrlrequestStatus::SUCCESS
                && !landed.is_empty()
                && let Err(e) = remote_allowed(&landed)
            {
                Err(format!("{}: redirected; {e}", self.url))
            } else if status == UrlrequestStatus::SUCCESS && (200..300).contains(&http) {
                Ok(std::mem::take(&mut self.pending.borrow_mut().data))
            } else if status == UrlrequestStatus::SUCCESS {
                Err(format!("{}: HTTP {http}", self.url))
            } else {
                Err(format!("{}: {:?}", self.url, request.request_error()))
            };
            let done = self.pending.borrow_mut().done.take();
            let raw = request.get_raw();
            REQUESTS.with(|v| v.borrow_mut().retain(|r| r.get_raw() != raw));
            if let Some(done) = done {
                done(result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_only() {
        assert!(remote_allowed("https://easylist.to/easylist/easylist.txt").is_ok());
        assert!(remote_allowed("HTTPS://example.org/hosts").is_ok());
        for bad in [
            "http://example.org/hosts",
            "ftp://example.org/list",
            "data:text/plain,example.org",
            "example.org/hosts",
            "",
        ] {
            assert!(remote_allowed(bad).is_err(), "{bad}");
        }
    }
}
