//! RPC `search.results` and `search.summary` (3.9.0): a search results page loaded out of
//! sight and read as text, for Pluck's Browser ("its our browser so we have some level of
//! control", the user). The page never becomes a tab or a pane. Since 3.11.0 both answer
//! the page's answer blocks too (`answers`: a schedule or standings table, the weather, a
//! conversion, a clock, a knowledge panel's facts), as the last reading that had any
//! found them: `search.results` with the results, `search.summary` once more at its end,
//! for a block that came after the results.
//!
//! The view is a CEF browser of its own (`SerpClient`), a child of the active window placed
//! left of its content, where nothing of it is drawn: no tab, no pane, no history entry
//! (only `BrowserEvent::Url` from a pane's handler records a visit), no session, no RPC
//! `tab.*` event, no title or URL in the statusbar. It is not hidden (`setHidden:`,
//! unmapped): a page Chromium thinks hidden skips animation frames and throttles its timers,
//! which a results page may wait on. Its handlers refuse focus (`on_set_focus`), popups,
//! downloads, file choosers, permission prompts and JavaScript dialogs; it is muted. It
//! shares the profile's cookies (the user's consent and sign-in, which is what makes the
//! page a results page), and Google sees the search as the user's.
//!
//! Every `POLL_RESULTS` (100 ms) until the results are answered, then every `POLL`, the
//! extractor (`js/serp.js`) reads it through DevTools `Runtime.evaluate` in the page's own
//! world (while the document still parses too: the extractor counts results once the
//! parser is past them); `ermine_core::serp` checks the answer and decides
//! (`Watch::step`): the results are answered as soon as there are some, the overview once
//! its text stops changing, and a page that is not a results page (consent, CAPTCHA,
//! sign-in, unknown) or that takes too long is answered with its status. The page closes
//! when the overview is final, on a newer search (one hidden page at a time), on any window
//! closing, and on quit; nothing it does outlives `Limits::life`. The log says statuses,
//! counts and times, never the query or a URL.

use super::*;
use crate::rpc::Responder;
use ermine_core::serp::{self as core, Answer, Limits, Page, Status, Step, Summary, Watch};
use ermine_rpc::{ERR_INVALID_PARAMS, ERR_NOT_READY, RpcError};
use serde_json::{Map, Value as Json, json};

/// The extractor (`(this file)(opts)`).
const SERP_JS: &str = include_str!("../js/serp.js");
/// How often the page is read until its results are answered (a reading of a real results
/// page costs a few milliseconds).
const POLL_RESULTS: Duration = Duration::from_millis(100);
/// How often it is read after that, while the overview is awaited.
const POLL: Duration = Duration::from_millis(250);
/// A finished overview is kept this long for a late `search.summary`.
const KEEP_DONE: Duration = Duration::from_secs(60);
/// `search.summary` waits this long by default, and at most `SUMMARY_WAIT_MAX`.
const SUMMARY_WAIT: Duration = Duration::from_secs(10);
const SUMMARY_WAIT_MAX: Duration = Duration::from_secs(20);

/// Test knob (debug builds only): a directory where every reading of a hidden page also
/// saves the page's DOM as `serp-<id>.html` (the latest reading wins), to make extractor
/// fixtures from real pages. Release builds never read it.
const DUMP_VAR: &str = "ERMINE_TEST_SERP_DUMP";

fn dump_dir() -> Option<std::path::PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var_os(DUMP_VAR)
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
}

/// Test knob (debug builds only): `ERMINE_TEST_SERP_SIZE=WxH`, the hidden page's size.
fn test_size() -> Option<(i32, i32)> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let v = std::env::var("ERMINE_TEST_SERP_SIZE").ok()?;
    let (w, h) = v.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?)).filter(|(w, h)| *w >= 320 && *h >= 240)
}

/// A hidden results page.
pub struct Serp {
    /// What RPC calls it (`search.summary`'s `id`).
    id: u64,
    browser: Browser,
    /// Keeps the DevTools observer alive.
    devtools: Option<Registration>,
    watch: Watch,
    started: Instant,
    /// The `search.results` call waiting for its answer.
    waiter: Option<Responder>,
    /// `search.summary` calls waiting, each with its deadline.
    summary_waiters: Vec<(Responder, Instant)>,
    /// A reading is on its way.
    reading: bool,
    /// The answer blocks read last (3.11.0; a reading with none keeps them).
    answers: Vec<Answer>,
    /// Asked to close; kept until CEF says it is gone (`browser_closed`), so a quit waits
    /// for it.
    closing: bool,
}

/// An overview that was final, kept for a late `search.summary` (None: there was none).
pub struct SerpDone {
    id: u64,
    summary: Option<Summary>,
    answers: Vec<Answer>,
    at: Instant,
}

/// `search.results`' answer (3.11.0: with the page's answer blocks).
fn results_json(
    id: u64,
    status: Status,
    page: Option<&Page>,
    pending: bool,
    answers: &[Answer],
) -> Json {
    json!({
        "id": id,
        "status": status.name(),
        "results": page.map_or(Vec::new(), |p| p.results.iter().map(core::hit_json).collect()),
        "summary": Json::Null,
        "summary_pending": pending,
        "answers": core::answers_json(answers),
    })
}

/// `search.summary`'s answer: `ok` with the overview, `none` (the page has none),
/// `pending` (not final within the wait; ask again) or `gone` (no such search, or long
/// over); 3.11.0: with the answer blocks as the page last showed them (a block that came
/// after the results).
fn summary_answer(id: u64, state: &str, summary: Option<&Summary>, answers: &[Answer]) -> Json {
    json!({
        "id": id,
        "status": state,
        "summary": core::summary_json(summary),
        "answers": core::answers_json(answers),
    })
}

impl Shell {
    /// `search.results {url, timeout_ms?}`: answered later through `responder`.
    pub(super) fn rpc_search_results(
        &mut self,
        p: &Map<String, Json>,
        responder: &mut Option<Responder>,
    ) -> Result<Json, RpcError> {
        let url = p
            .get("url")
            .and_then(Json::as_str)
            .and_then(core::web_url)
            .ok_or_else(|| RpcError::new(ERR_INVALID_PARAMS, "url: an http(s) address"))?;
        let mut limits = Limits::default();
        if let Some(ms) = p.get("timeout_ms").and_then(Json::as_u64) {
            limits.results = Duration::from_millis(ms.clamp(1_000, 20_000));
        }
        if !self.cef_ready || self.window.is_none() {
            return Err(RpcError::new(
                ERR_NOT_READY,
                "the browser is still starting",
            ));
        }
        // One hidden page at a time: a newer search takes the place of the one running.
        self.serp_close_all(Status::Cancelled);
        self.next_serp += 1;
        let id = self.next_serp;
        let Some(browser) = self.serp_create(&url) else {
            tracing::info!(id, "search: no view for the hidden page");
            return Ok(results_json(id, Status::Failed, None, false, &[]));
        };
        tracing::info!(
            id,
            browser = browser.identifier(),
            "search: hidden page opened"
        );
        let now = Instant::now();
        self.serps.push(Serp {
            id,
            browser,
            devtools: None,
            watch: Watch::new(now, limits),
            started: now,
            waiter: responder.take(),
            summary_waiters: Vec::new(),
            reading: false,
            answers: Vec::new(),
            closing: false,
        });
        self.call_after(POLL_RESULTS, move |s| s.serp_poll(id));
        Ok(Json::Null)
    }

    /// `search.summary {id, timeout_ms?}`: the overview of search `id`, once final.
    pub(super) fn rpc_search_summary(
        &mut self,
        p: &Map<String, Json>,
        responder: &mut Option<Responder>,
    ) -> Result<Json, RpcError> {
        let id = p
            .get("id")
            .and_then(Json::as_u64)
            .ok_or_else(|| RpcError::new(ERR_INVALID_PARAMS, "id: a search's id"))?;
        let wait = p
            .get("timeout_ms")
            .and_then(Json::as_u64)
            .map_or(SUMMARY_WAIT, |ms| {
                Duration::from_millis(ms).min(SUMMARY_WAIT_MAX)
            });
        self.serps_done.retain(|d| d.at.elapsed() < KEEP_DONE);
        if let Some(d) = self.serps_done.iter().find(|d| d.id == id) {
            let state = if d.summary.is_some() { "ok" } else { "none" };
            return Ok(summary_answer(id, state, d.summary.as_ref(), &d.answers));
        }
        let Some(serp) = self.serps.iter_mut().find(|s| s.id == id && !s.closing) else {
            return Ok(summary_answer(id, "gone", None, &[]));
        };
        if wait.is_zero() {
            return Ok(summary_answer(id, "pending", None, &serp.answers));
        }
        if let Some(r) = responder.take() {
            serp.summary_waiters.push((r, Instant::now() + wait));
            self.call_after(wait, move |s| s.serp_summary_due(id));
        }
        Ok(Json::Null)
    }

    /// The view: a child of the active window, left of its content.
    fn serp_create(&mut self, url: &str) -> Option<Browser> {
        let window = self.window.clone()?;
        let mut rect = self.content_rect();
        rect.width = rect.width.max(800);
        rect.height = rect.height.max(600);
        // Test knob (debug builds only): the size of a user's window, to see the page a
        // hidden Ermine with no window of that size is not shown.
        if let Some((w, h)) = test_size() {
            rect.width = w;
            rect.height = h;
        }
        rect.x = -(rect.width + 64);
        let parent = platform::parent_handle(&window);
        let mut info = WindowInfo::default().set_as_child(parent, &rect);
        info.runtime_style = RuntimeStyle::ALLOY;
        let mut client = SerpClient::new();
        let settings = self.browser_settings_for(url);
        let cef_url = CefString::from(url);
        let browser = browser_host_create_browser_sync(
            Some(&info),
            Some(&mut client),
            Some(&cef_url),
            Some(&settings),
            None,
            None,
        )?;
        if let Some(h) = browser.host() {
            h.set_audio_muted(1);
        }
        Some(browser)
    }

    /// Read search `id`'s page (one reading at a time).
    fn serp_poll(&mut self, id: u64) {
        let Some(serp) = self.serps.iter_mut().find(|s| s.id == id && !s.closing) else {
            return;
        };
        // Nothing outlives its life, a reading that never came back included.
        if serp.watch.expired(Instant::now()) {
            tracing::info!(id, "search: hidden page timed out");
            let last = serp.watch.answered().then_some(None);
            self.serp_finish(id, Some(Status::Timeout), last);
            return;
        }
        let poll = if serp.watch.answered() {
            POLL
        } else {
            POLL_RESULTS
        };
        if serp.reading {
            self.call_after(poll, move |s| s.serp_poll(id));
            return;
        }
        let Some(host) = serp.browser.host() else {
            self.serp_finish(id, Some(Status::Failed), None);
            return;
        };
        if serp.devtools.is_none() {
            let mut observer = ErmineDevToolsObserver::new();
            serp.devtools = host.add_dev_tools_message_observer(Some(&mut observer));
        }
        // After the results, a collapsed overview's "Show more" is clicked once.
        let mut code = format!("({SERP_JS})({{\"expand\": {}}})", serp.watch.answered());
        if dump_dir().is_some() {
            code = format!(
                "(function(){{const r={code};if(r&&typeof r==='object'&&document.documentElement)r._dom=document.documentElement.outerHTML;return r;}})()"
            );
        }
        let browser_id = serp.browser.identifier();
        serp.reading = true;
        self.next_js_id += 1;
        let message = self.next_js_id;
        let bytes = frames::message(
            message,
            None,
            "Runtime.evaluate",
            json!({"expression": code, "returnByValue": true}),
        );
        if host.send_dev_tools_message(Some(&bytes)) == 0 {
            self.serp_read(id, Err("DevTools refused the call".into()));
            return;
        }
        let callback: JsCallback = Box::new(move |s: &mut Shell, r| s.serp_read(id, r));
        self.pending_js.insert(message, (browser_id, callback));
    }

    /// A reading of search `id`'s page came back.
    fn serp_read(&mut self, id: u64, result: Result<Json, String>) {
        let now = Instant::now();
        let page = match result {
            Ok(v) => {
                if let (Some(dir), Some(dom)) = (dump_dir(), v.get("_dom").and_then(Json::as_str)) {
                    let _ = std::fs::write(dir.join(format!("serp-{id}.html")), dom);
                }
                Some(core::read(&v))
            }
            Err(e) => {
                tracing::debug!(id, "search: reading failed: {e}");
                None
            }
        };
        let Some(serp) = self.serps.iter_mut().find(|s| s.id == id && !s.closing) else {
            return;
        };
        serp.reading = false;
        if let Some(p) = page.as_ref().filter(|p| !p.answers.is_empty()) {
            serp.answers = p.answers.clone();
        }
        let step = serp.watch.step(now, page.as_ref());
        let poll = if serp.watch.answered() {
            POLL
        } else {
            POLL_RESULTS
        };
        let ms = now.saturating_duration_since(serp.started).as_millis() as u64;
        let waiter = match step {
            Step::Results => serp.waiter.take(),
            _ => None,
        };
        let answers = serp.answers.clone();
        match step {
            Step::Wait => self.call_after(poll, move |s| s.serp_poll(id)),
            Step::Results => {
                let page = page.as_ref();
                let n = page.map_or(0, |p| p.results.len());
                tracing::info!(
                    id,
                    results = n,
                    answers = answers.len(),
                    ms,
                    "search: results"
                );
                if let Some(r) = waiter {
                    r.ok(results_json(id, Status::Ok, page, true, &answers));
                }
                self.call_after(POLL, move |s| s.serp_poll(id));
            }
            Step::Stop(status) => {
                tracing::info!(id, status = status.name(), ms, "search: no results");
                self.serp_finish(id, Some(status), None);
            }
            Step::Summary(summary) => {
                tracing::info!(
                    id,
                    overview = summary.as_ref().map_or(0, |s| s.text.chars().count()),
                    sources = summary.as_ref().map_or(0, |s| s.sources.len()),
                    ms,
                    "search: overview final"
                );
                self.serp_finish(id, None, Some(summary));
            }
        }
    }

    /// `search.summary` calls on search `id` whose wait is over: `pending`.
    fn serp_summary_due(&mut self, id: u64) {
        let now = Instant::now();
        let Some(serp) = self.serps.iter_mut().find(|s| s.id == id) else {
            return;
        };
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut serp.summary_waiters)
            .into_iter()
            .partition(|(_, at)| *at <= now);
        serp.summary_waiters = later;
        for (r, _) in due {
            r.ok(summary_answer(id, "pending", None, &serp.answers));
        }
    }

    /// Search `id` is over: its `search.results` call answered with `status` when it is
    /// still waiting, its `search.summary` calls with `summary` (Some(None): the page has
    /// no overview; None: it never got that far), the overview kept for a late call, and
    /// the page closed.
    fn serp_finish(&mut self, id: u64, status: Option<Status>, summary: Option<Option<Summary>>) {
        let Some(serp) = self.serps.iter_mut().find(|s| s.id == id && !s.closing) else {
            return;
        };
        serp.closing = true;
        // A hidden start's idle clock counts from the end of its last search.
        self.hidden.activity(Instant::now());
        if let Some(r) = serp.waiter.take() {
            r.ok(results_json(
                id,
                status.unwrap_or(Status::Failed),
                None,
                false,
                &[],
            ));
        }
        let state = match &summary {
            Some(Some(_)) => "ok",
            Some(None) => "none",
            None => "gone",
        };
        let answers = std::mem::take(&mut serp.answers);
        for (r, _) in std::mem::take(&mut serp.summary_waiters) {
            r.ok(summary_answer(
                id,
                state,
                summary.as_ref().and_then(Option::as_ref),
                &answers,
            ));
        }
        match serp.browser.host() {
            Some(host) => host.close_browser(1),
            // No host to close: nothing will report it gone, so it goes now.
            None => {
                let b = serp.browser.identifier();
                self.serps.retain(|s| s.browser.identifier() != b);
            }
        }
        if let Some(summary) = summary {
            self.serps_done.retain(|d| d.at.elapsed() < KEEP_DONE);
            self.serps_done.push(SerpDone {
                id,
                summary,
                answers,
                at: Instant::now(),
            });
        }
    }

    /// Close every hidden page (a newer search, a window closing, quit), each answered
    /// with `status`.
    pub(super) fn serp_close_all(&mut self, status: Status) {
        let live: Vec<u64> = self
            .serps
            .iter()
            .filter(|s| !s.closing)
            .map(|s| s.id)
            .collect();
        for id in live {
            tracing::debug!(id, status = status.name(), "search: hidden page closed");
            self.serp_finish(id, Some(status), None);
        }
    }

    /// CEF says browser `browser` is gone: a hidden page's entry goes (one that closed on
    /// its own is answered as failed first). True when it was one.
    pub(super) fn serp_browser_closed(&mut self, browser: i32) -> bool {
        let Some(i) = self
            .serps
            .iter()
            .position(|s| s.browser.identifier() == browser)
        else {
            return false;
        };
        if !self.serps[i].closing {
            let id = self.serps[i].id;
            self.serp_finish(id, Some(Status::Failed), None);
        }
        self.serps.remove(i);
        true
    }

    /// Hidden pages whose browsers still exist (`total_browsers`: a quit waits for them).
    pub(super) fn serp_browsers(&self) -> usize {
        self.serps.len()
    }
}

// The hidden page's own handlers: nothing it does reaches the user.
wrap_client! {
    struct SerpClient;

    impl Client {
        fn focus_handler(&self) -> Option<FocusHandler> {
            Some(SerpFocusHandler::new())
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(SerpLifeSpanHandler::new())
        }
        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(SerpJsdialogHandler::new())
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(SerpRequestHandler::new())
        }
        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(SerpDownloadHandler::new())
        }
        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(SerpPermissionHandler::new())
        }
        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(SerpDialogHandler::new())
        }
    }
}

wrap_focus_handler! {
    struct SerpFocusHandler;

    impl FocusHandler {
        /// Never: the keyboard stays where the user has it.
        fn on_set_focus(&self, _browser: Option<&mut Browser>, _source: FocusSource) -> ::std::os::raw::c_int {
            1
        }
    }
}

wrap_life_span_handler! {
    struct SerpLifeSpanHandler;

    impl LifeSpanHandler {
        fn do_close(&self, browser: Option<&mut Browser>) -> ::std::os::raw::c_int {
            if cfg!(target_os = "macos") {
                // As a pane's (`ErmineLifeSpanHandler::do_close`): 0 would close the window.
                if let Some(handle) = browser.and_then(|b| b.host()).map(|h| h.window_handle()) {
                    shell_call(move |_| platform::destroy_child(handle));
                }
                1
            } else {
                0
            }
        }
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let id = browser_id(browser);
            tracing::debug!(id, "search: hidden page gone");
            send(UserEvent::Browser(BrowserEvent::Closed { id }));
        }
        /// No new windows or tabs from a hidden page.
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            _target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            1
        }
    }
}

wrap_jsdialog_handler! {
    struct SerpJsdialogHandler;

    impl JsdialogHandler {
        /// Suppressed: CEF answers the page as if the user dismissed it.
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            _origin_url: Option<&CefString>,
            _dialog_type: JsdialogType,
            _message_text: Option<&CefString>,
            _default_prompt_text: Option<&CefString>,
            _callback: Option<&mut JsdialogCallback>,
            suppress_message: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            if let Some(s) = suppress_message {
                *s = 1;
            }
            0
        }
        /// Leaving is always allowed.
        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _message_text: Option<&CefString>,
            _is_reload: ::std::os::raw::c_int,
            callback: Option<&mut JsdialogCallback>,
        ) -> ::std::os::raw::c_int {
            match callback {
                Some(cb) => {
                    cb.cont(1, None);
                    1
                }
                None => 0,
            }
        }
    }
}

wrap_request_handler! {
    struct SerpRequestHandler;

    impl RequestHandler {
        /// The page goes nowhere but http(s).
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: ::std::os::raw::c_int,
            _is_redirect: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let main = frame.is_some_and(|f| f.is_main() != 0);
            let web = request.is_some_and(|r| {
                let url = userfree(&r.url());
                url.starts_with("https://") || url.starts_with("http://")
            });
            i32::from(main && !web)
        }
        /// No tab from a hidden page.
        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _target_url: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            1
        }
    }
}

wrap_download_handler! {
    struct SerpDownloadHandler;

    impl DownloadHandler {
        /// Nothing is downloaded.
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            0
        }
    }
}

wrap_permission_handler! {
    struct SerpPermissionHandler;

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> ::std::os::raw::c_int {
            match callback {
                Some(cb) => {
                    cb.cont(0);
                    1
                }
                None => 0,
            }
        }
        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            _requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> ::std::os::raw::c_int {
            match callback {
                Some(cb) => {
                    cb.cont(PermissionRequestResult::DENY);
                    1
                }
                None => 0,
            }
        }
    }
}

wrap_dialog_handler! {
    struct SerpDialogHandler;

    impl DialogHandler {
        /// No file chooser.
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _mode: FileDialogMode,
            _title: Option<&CefString>,
            _default_file_path: Option<&CefString>,
            _accept_filters: Option<&mut CefStringList>,
            _accept_extensions: Option<&mut CefStringList>,
            _accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> ::std::os::raw::c_int {
            match callback {
                Some(cb) => {
                    cb.cancel();
                    1
                }
                None => 0,
            }
        }
    }
}
