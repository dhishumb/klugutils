//! The `ermine://` scheme (and `qute://` as an alias): a CEF scheme handler factory whose
//! resource handlers ask the shell to render the page on the main thread, then serve the
//! bytes to Chromium's IO thread.

use crate::shell::{self, ThreadSafe, call_on_main};
use cef::*;
use std::sync::{Arc, Mutex};

pub use crate::custom_schemes::{SCHEMES, scheme_options};

/// A rendered page.
#[derive(Clone, Debug)]
pub struct Page {
    pub status: i32,
    pub mime: String,
    pub body: Vec<u8>,
    /// Send the browser here instead (a 302: the action URL stays out of the history).
    pub redirect: Option<String>,
}

impl Page {
    pub fn html(body: String) -> Self {
        Self {
            status: 200,
            mime: "text/html".into(),
            body: body.into_bytes(),
            redirect: None,
        }
    }

    pub fn redirect(url: &str) -> Self {
        Self {
            status: 302,
            mime: "text/html".into(),
            body: Vec::new(),
            redirect: Some(url.to_string()),
        }
    }

    /// A 204: the navigation that asked ends without leaving the page it came from (the
    /// warning page's actions, which navigate the tab themselves).
    pub fn no_content() -> Self {
        Self {
            status: 204,
            mime: "text/html".into(),
            body: Vec::new(),
            redirect: None,
        }
    }

    pub fn forbidden(why: &str) -> Self {
        Self {
            status: 403,
            mime: "text/html".into(),
            body: format!(
                "<!doctype html><meta charset=\"utf-8\"><title>Refused</title>\
                 <h1>Refused</h1><p>{}</p>",
                shell::pages::esc(why)
            )
            .into_bytes(),
            redirect: None,
        }
    }

    pub fn text(body: String) -> Self {
        Self {
            status: 200,
            mime: "text/plain".into(),
            body: body.into_bytes(),
            redirect: None,
        }
    }

    pub fn not_found(what: &str) -> Self {
        Self {
            status: 404,
            mime: "text/html".into(),
            body: format!(
                "<!doctype html><meta charset=\"utf-8\"><title>Not found</title>\
                 <h1>No such page</h1><p>{}</p>",
                shell::pages::esc(what)
            )
            .into_bytes(),
            redirect: None,
        }
    }
}

/// Register the factory for every scheme (browser process, after context initialization).
pub fn register() {
    for scheme in SCHEMES {
        let mut factory = ErmineSchemeFactory::new();
        if register_scheme_handler_factory(Some(&CefString::from(scheme)), None, Some(&mut factory))
            == 0
        {
            tracing::error!("registering the {scheme}:// scheme handler failed");
        }
    }
}

/// Register the factory on a private window's own request context: the global
/// registration covers only the global context, so `ermine://` pages failed there with
/// `ERR_UNKNOWN_URL_SCHEME` (the start page of every private window included).
pub fn register_on(context: &RequestContext) {
    for scheme in SCHEMES {
        let mut factory = ErmineSchemeFactory::new();
        if context.register_scheme_handler_factory(
            Some(&CefString::from(scheme)),
            None,
            Some(&mut factory),
        ) == 0
        {
            tracing::error!(
                "registering the {scheme}:// scheme handler on a private context failed"
            );
        }
    }
}

wrap_scheme_handler_factory! {
    struct ErmineSchemeFactory;

    impl SchemeHandlerFactory {
        fn create(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _scheme_name: Option<&CefString>,
            _request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            // The document the request comes from: for a link click, the frame still shows
            // the page with the link. Page actions check it (`Shell::page_action`).
            let initiator = frame
                .map(|f| CefString::from(&f.url()).to_string())
                .unwrap_or_default();
            tracing::debug!(initiator, "scheme: create");
            Some(ErmineResourceHandler::new(
                Arc::new(Mutex::new(Served::default())),
                initiator,
            ))
        }
    }
}

#[derive(Default)]
struct Served {
    page: Option<Page>,
    offset: usize,
}

wrap_resource_handler! {
    struct ErmineResourceHandler {
        served: Arc<Mutex<Served>>,
        initiator: String,
    }

    impl ResourceHandler {
        fn open(
            &self,
            request: Option<&mut Request>,
            handle_request: Option<&mut ::std::os::raw::c_int>,
            callback: Option<&mut Callback>,
        ) -> ::std::os::raw::c_int {
            tracing::debug!("scheme: ope");
            let (Some(request), Some(cb)) = (request, callback) else { return 0 };
            let url = CefString::from(&request.url()).to_string();
            if let Some(h) = handle_request {
                *h = 0;
            }
            let cb = ThreadSafe(cb.clone());
            let served = self.served.clone();
            let initiator = self.initiator.clone();
            // Rendering needs the shell (bookmarks, tabs, config): main thread, then resume.
            call_on_main(move |s| {
                let page = s.render_page(&url, &initiator);
                if let Ok(mut g) = served.lock() {
                    g.page = Some(page);
                    g.offset = 0;
                }
                cb.0.cont();
            });
            1
        }

        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            redirect_url: Option<&mut CefString>,
        ) {
            tracing::debug!("scheme: response_headers");
            let Some(response) = response else { return };
            let g = self.served.lock().unwrap();
            let Some(page) = &g.page else {
                response.set_status(500);
                return;
            };
            response.set_status(page.status);
            // Write into CEF's string in place: assigning a new `CefString` would only
            // replace the wrapper and the redirect would be lost.
            if let (Some(to), Some(r)) = (&page.redirect, redirect_url)
                && !r.try_set(to)
            {
                tracing::error!("scheme: could not set the redirect to {to}");
            }
            response.set_mime_type(Some(&CefString::from(page.mime.as_str())));
            response.set_charset(Some(&CefString::from("utf-8")));
            if let Some(len) = response_length {
                *len = page.body.len() as i64;
            }
        }

        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: ::std::os::raw::c_int,
            bytes_read: Option<&mut ::std::os::raw::c_int>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> ::std::os::raw::c_int {
            tracing::debug!("scheme: read");
            let mut g = self.served.lock().unwrap();
            let Some(page) = &g.page else { return 0 };
            let remaining = page.body.len().saturating_sub(g.offset);
            let n = remaining.min(bytes_to_read.max(0) as usize);
            if n == 0 {
                if let Some(b) = bytes_read {
                    *b = 0;
                }
                return 0;
            }
            // SAFETY: CEF guarantees `data_out` has room for `bytes_to_read` bytes; n <= that.
            unsafe {
                std::ptr::copy_nonoverlapping(page.body[g.offset..].as_ptr(), data_out, n);
            }
            g.offset += n;
            if let Some(b) = bytes_read {
                *b = n as i32;
            }
            1
        }
    }
}
