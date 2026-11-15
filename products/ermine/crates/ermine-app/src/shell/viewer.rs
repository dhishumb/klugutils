//! The JSON and Markdown viewers (`content.viewer.json`, `content.viewer.markdown`). When a
//! pane's document finishes loading, `viewer_probe` asks the page (`js/viewer.js`) for its
//! MIME type, URL and text length; a document that qualifies
//! (`ermine_core::viewer::classify`, the setting for its URL, the size cap) hands over its
//! text, which is rendered on a worker thread and shown in front of the original `<pre>`
//! in the same document. Never in an `ermine://` page: the HTML stays in the document's
//! own origin, so relative links resolve against it and it gains no privileges.

use super::*;
use ermine_core::viewer;

const VIEWER_JS: &str = include_str!("../js/viewer.js");

/// What every load asks the page: a value, no global left behind (`viewer.js` is
/// installed only in documents a viewer takes, in Ermine's world). Asked in the page's own
/// world: Ermine's would cost a round trip more on every load (`world.rs`), and a page that
/// lies about its type only gets its own text shown.
const PROBE_JS: &str = "({type: document.contentType, url: location.href})";

impl Shell {
    /// Pane `id` finished loading: render its document if it is JSON or Markdown and the
    /// viewer is on for its URL.
    pub(super) fn viewer_probe(&mut self, id: i32) {
        let Some(url) = self.pane_by_id(id).map(|p| p.url.clone()) else {
            return;
        };
        // Cheap checks first: most loads are web pages with both viewers on, and those
        // cost one DevTools round trip.
        if !matches!(
            url::Url::parse(&url)
                .map(|u| u.scheme().to_string())
                .as_deref(),
            Ok("http" | "https" | "file")
        ) {
            return;
        }
        let on = |s: &Shell, kind: viewer::Kind, url: &str| {
            s.core.config.get_for(kind.setting(), Some(url)).as_bool() == Some(true)
        };
        if !on(self, viewer::Kind::Json, &url) && !on(self, viewer::Kind::Markdown, &url) {
            return;
        }
        self.eval_page_result_in(id, PROBE_JS, move |s, result| {
            let Ok(v) = result else {
                return;
            };
            let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
            let url = v.get("url").and_then(|t| t.as_str()).unwrap_or("");
            let Some(kind) = viewer::classify(ty, url) else {
                return;
            };
            if !on(s, kind, url) {
                return;
            }
            let url = url.to_string();
            // The cap in UTF-16 units is at most the byte length, so the page only drops
            // what is certainly too long; `viewer::render` checks the bytes.
            let code = format!(
                "{VIEWER_JS}\n__ermine_viewer.text({}, {})",
                serde_json::to_string(&url).expect("json"),
                viewer::max_text(kind)
            );
            s.eval_js_result_in(id, &code, move |_, result| match result {
                Ok(serde_json::Value::String(text)) => viewer_render(id, kind, url, text),
                _ => tracing::debug!(id, ?kind, url, "viewer: left raw"),
            });
        });
    }

    /// Send the scripts in `calls` to pane `id` one after the other, each once the page
    /// answered the one before: `__ermine_viewer.part` per piece of the HTML, then `show`.
    /// The page answers false when it no longer shows the document.
    fn viewer_send(&mut self, id: i32, url: String, mut calls: VecDeque<String>) {
        let Some(code) = calls.pop_front() else {
            return;
        };
        self.eval_js_result_in(id, &code, move |s, result| match result {
            Ok(serde_json::Value::Bool(true)) if !calls.is_empty() => {
                s.viewer_send(id, url, calls);
            }
            Ok(v) => tracing::debug!(id, url, shown = %v, "viewer"),
            Err(e) => tracing::info!(id, url, "viewer: page refused the view: {e}"),
        });
    }
}

/// HTML goes to the page in pieces of this many bytes. CEF parses a DevTools message on
/// the main thread: one 20 MB message (a 5 MB JSON document) froze the browser for 1.6 s,
/// a piece costs a pump of tens of ms.
const PIECE: usize = 1024 * 1024;

/// Render on a worker thread (JSON up to `viewer::MAX_TEXT` takes a few hundred ms,
/// crafted Markdown seconds), quote the result as scripts there too (tens of MB), and
/// send them from the main thread, in the pane's window.
fn viewer_render(id: i32, kind: viewer::Kind, url: String, text: String) {
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let Some(html) = viewer::render(kind, &text) else {
            tracing::debug!(id, ?kind, bytes = text.len(), "viewer: left raw");
            return;
        };
        let js = |s: &str| serde_json::to_string(s).expect("json");
        let mut calls = VecDeque::new();
        let mut start = 0;
        while start < html.len() {
            let mut end = (start + PIECE).min(html.len());
            while !html.is_char_boundary(end) {
                end -= 1;
            }
            calls.push_back(format!(
                "{VIEWER_JS}\n__ermine_viewer.part({}, {})",
                js(&url),
                js(&html[start..end])
            ));
            start = end;
        }
        calls.push_back(format!(
            "{VIEWER_JS}\n__ermine_viewer.show({}, {})",
            js(&url),
            js(viewer::CSS)
        ));
        tracing::debug!(
            id,
            ?kind,
            bytes = text.len(),
            html = html.len(),
            ms = started.elapsed().as_millis() as u64,
            "viewer: rendered"
        );
        call_on_main(move |s| s.with_browser_window(Some(id), |s| s.viewer_send(id, url, calls)));
    });
}
