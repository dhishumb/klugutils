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

/// GET `url`; `done` gets the body, or an error with the CEF error code / HTTP status.
/// `file://` paths are read directly.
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
            let result = if status == UrlrequestStatus::SUCCESS && (200..300).contains(&http) {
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
