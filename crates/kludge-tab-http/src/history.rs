//! Request history (`'`): every send, newest first, searchable, with its
//! request and response kept.
//!
//! Rows live in `http/history` (key = the send's time in microseconds,
//! big-endian, so the store's order is the time order; capped at
//! `HISTORY_LIMIT`). Each [`HistoryEntry`] carries the request as sent
//! from the tab (a `SavedRequest` snapshot) and the response's status
//! line and headers; the body goes to `http/history_body` under the same
//! key, cut at `[http] history_body_kb` (256 KB) - so opening the list
//! reads small rows, and a body is read only when `Enter` loads it or `D`
//! diffs against it.
//!
//! In the overlay: `/` searches (every word must appear in the method,
//! URL, status, date, request name or collection - or, through the
//! store's full-text index (`http/history` + `http/history_body`, FTS5),
//! in the method, URL, status or the kept response body, each word also
//! as a prefix; a body match shows its snippet; typing filters live),
//! `f` cycles a collection filter, `Enter` / `l` loads the request and
//! its response into the request tab, `d` deletes the entry, `X` clears
//! the history (`y`), `Esc` clears the search / filter (then closes), `q`
//! / `'` close.

use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use serde::{Deserialize, Serialize};

use crate::{
    HttpTab, METHODS, ResponseState, SavedRequest, SidebarRef, StatusKind, TREE_HISTORY,
    format_size, friendly_age, method_color, now_micros,
};

/// Response bodies of history entries (same keys as `http/history`).
pub(crate) const TREE_HISTORY_BODY: &str = kludge_storage::HTTP_HISTORY_BODY_TABLE;

/// One send.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub(crate) struct HistoryEntry {
    pub ts: i64,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub elapsed_ms: u128,
    pub size_bytes: usize,
    /// `collection/name` of the saved request the tab had open.
    pub request_name: Option<String>,
    pub env_name: Option<String>,
    /// The collection of that request (the `f` filter).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    /// The request as it was sent from the tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<SavedRequest>,
    /// The response's status line and headers (the body is in
    /// `http/history_body`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<HistResponse>,
}

/// What a history entry keeps of the response besides its body.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub(crate) struct HistResponse {
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    /// The body was cut at the cap (or not kept at all).
    pub body_cut: bool,
}

/// The overlay's search state.
#[derive(Default)]
pub(crate) struct HistState {
    /// `/` being typed.
    pub query: Option<String>,
    /// The search in force (live while typing).
    pub filter: String,
    /// `f`: only this collection's sends.
    pub coll: Option<String>,
    /// `history_cache` indexes that pass, in order.
    pub shown: Vec<usize>,
    /// Each cached entry's search text, lowercased.
    pub hay: Vec<String>,
    /// Full-text matches of the search in force, by entry time: the
    /// snippet where the words were found (shown under body matches).
    pub snippets: std::collections::HashMap<i64, String>,
    /// `X` asked: `y` clears.
    pub confirm_clear: bool,
}

/// The search text of `e`: method, URL (masked, as shown and as the
/// full-text index holds it), status, date, request, collection.
pub(crate) fn hay_of(e: &HistoryEntry) -> String {
    format!(
        "{} {} {} {} {} {}",
        e.method,
        kludge_storage::mask_query(&e.url),
        e.status,
        crate::cookies::date_time(e.ts / 1_000_000),
        e.request_name.as_deref().unwrap_or(""),
        e.collection.as_deref().unwrap_or("")
    )
    .to_lowercase()
}

/// Indexes of the entries whose `hay` holds every word of `query` (any
/// case) and whose collection is `coll` (when set).
pub(crate) fn filter_indices(
    hay: &[String],
    entries: &[HistoryEntry],
    query: &str,
    coll: Option<&str>,
) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    (0..hay.len())
        .filter(|&i| {
            coll.is_none_or(|c| entries[i].collection.as_deref() == Some(c))
                && words.iter().all(|w| hay[i].contains(w.as_str()))
        })
        .collect()
}

/// Most full-text matches one history search asks the store for.
const TEXT_LIMIT: usize = 1000;

/// The store's full-text matches for `query` (method, URL, status,
/// body): entry time -> snippet. Empty without a text index or a query.
pub(crate) fn text_matches(
    kv: &dyn kludge_storage::KvStore,
    query: &str,
) -> std::collections::HashMap<i64, String> {
    let Some(ts) = kv.text_search() else {
        return Default::default();
    };
    if query.trim().is_empty() {
        return Default::default();
    }
    ts.search(TREE_HISTORY, query, TEXT_LIMIT)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|h| {
            let key: [u8; 8] = kludge_storage::fts::id_key(&h.id)?.try_into().ok()?;
            Some((i64::from_be_bytes(key), h.snippet))
        })
        .collect()
}

/// The search over `entries` (their `hay`): every word in the line
/// ([`filter_indices`]) or a full-text match ([`text_matches`]: the body
/// too), in `coll` when set; the indexes in order and the full-text
/// snippets by entry time. The overlay's `/` and `kludge http history`.
pub(crate) fn matching(
    kv: &dyn kludge_storage::KvStore,
    hay: &[String],
    entries: &[HistoryEntry],
    query: &str,
    coll: Option<&str>,
) -> (Vec<usize>, std::collections::HashMap<i64, String>) {
    let mut shown = filter_indices(hay, entries, query, coll);
    let snippets = text_matches(kv, query);
    if !snippets.is_empty() {
        let extra = (0..entries.len()).filter(|&i| {
            let e = &entries[i];
            snippets.contains_key(&e.ts) && coll.is_none_or(|c| e.collection.as_deref() == Some(c))
        });
        shown.extend(extra);
        shown.sort_unstable();
        shown.dedup();
    }
    (shown, snippets)
}

/// Every history entry, newest first.
pub(crate) fn load(kv: &dyn kludge_storage::KvStore) -> Vec<HistoryEntry> {
    let mut out: Vec<HistoryEntry> = kv
        .iter(TREE_HISTORY, 0, usize::MAX)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, v)| serde_json::from_slice::<HistoryEntry>(&v).ok())
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.ts));
    out
}

/// The kept body of the entry at `ts` (empty when none was kept).
pub(crate) fn body_of(kv: &dyn kludge_storage::KvStore, ts: i64) -> String {
    kv.get(TREE_HISTORY_BODY, &ts.to_be_bytes())
        .ok()
        .flatten()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// `body` cut to at most `cap` bytes on a char boundary.
fn capped(body: &str, cap: usize) -> &str {
    if body.len() <= cap {
        return body;
    }
    let mut at = cap;
    while !body.is_char_boundary(at) {
        at -= 1;
    }
    &body[..at]
}

impl HttpTab {
    /// Record a finished send: the entry (with the tab's request) and its
    /// body (capped), then trim past `HISTORY_LIMIT`.
    pub(crate) fn append_history(&self, r: &crate::DoneResponse) -> Option<i64> {
        let (request_name, collection) = match self.current {
            Some(SidebarRef::Request { col, req }) => match self
                .collections
                .get(col)
                .and_then(|c| Some((c, c.requests.get(req)?)))
            {
                Some((c, saved)) => (
                    Some(format!("{}/{}", c.name, saved.name)),
                    Some(c.name.clone()),
                ),
                None => (None, None),
            },
            _ => (None, None),
        };
        let env_name = self
            .active_env
            .and_then(|i| self.envs.get(i))
            .map(|e| e.name.clone());
        let mut req = request_of!(self);
        // A one-shot auth (`send --edit`'s, the `w` picker's): the preset,
        // or `Bearer ********` - never its token - and no Authorization
        // header, as sent.
        if let Some(a) = &self.sent_auth {
            req.auth = a.clone();
            req.headers
                .retain(|h| !h.key.trim().eq_ignore_ascii_case("authorization"));
        }
        req.name = request_name
            .as_deref()
            .and_then(|n| n.split_once('/'))
            .map(|(_, n)| n.to_string())
            .unwrap_or_default();
        let cap = self.history_body_kb.saturating_mul(1024);
        let body = capped(&r.body, cap);
        let entry = HistoryEntry {
            ts: now_micros(),
            method: r.method.clone(),
            url: r.url.clone(),
            status: r.status,
            elapsed_ms: r.elapsed_ms,
            size_bytes: r.size_bytes,
            request_name,
            env_name,
            collection,
            request: Some(req),
            response: Some(HistResponse {
                status_text: r.status_text.clone(),
                headers: r.headers.clone(),
                body_cut: body.len() < r.body.len() || r.truncated,
            }),
        };
        let Ok(bytes) = serde_json::to_vec(&entry) else {
            return None;
        };
        let key = entry.ts.to_be_bytes();
        let _ = self.kv.put(TREE_HISTORY, &key, &bytes);
        if !body.is_empty() {
            let _ = self.kv.put(TREE_HISTORY_BODY, &key, body.as_bytes());
        }
        // Trim the oldest entries (and their bodies) past the cap.
        let len = self.kv.len(TREE_HISTORY).unwrap_or(0);
        if len > crate::HISTORY_LIMIT {
            let stale = self
                .kv
                .iter_keys(TREE_HISTORY, 0, len - crate::HISTORY_LIMIT)
                .unwrap_or_default();
            for k in stale {
                let _ = self.kv.delete(TREE_HISTORY, &k);
                let _ = self.kv.delete(TREE_HISTORY_BODY, &k);
            }
        }
        let _ = self.kv.flush();
        Some(entry.ts)
    }

    /// `'`: open the overlay over every entry.
    pub(crate) fn open_history(&mut self) {
        self.history_cache = load(&*self.kv);
        self.hist = HistState {
            hay: self.history_cache.iter().map(hay_of).collect(),
            ..HistState::default()
        };
        self.refilter_history();
        self.history_cursor = 0;
        self.history_open = true;
    }

    pub(crate) fn close_history(&mut self) {
        self.history_open = false;
        self.history_cache.clear();
        self.hist = HistState::default();
    }

    /// Recompute `hist.shown` from the search and the collection filter:
    /// the substring match over the cached lines, plus the store's
    /// full-text matches (which reach into the response bodies).
    pub(crate) fn refilter_history(&mut self) {
        let q = self
            .hist
            .query
            .as_deref()
            .unwrap_or(&self.hist.filter)
            .to_string();
        let (shown, snippets) = matching(
            &*self.kv,
            &self.hist.hay,
            &self.history_cache,
            &q,
            self.hist.coll.as_deref(),
        );
        self.hist.snippets = snippets;
        self.hist.shown = shown;
        let n = self.hist.shown.len();
        self.history_cursor = self.history_cursor.min(n.saturating_sub(1));
    }

    /// The entry under the cursor (an index into `history_cache`).
    fn history_selected(&self) -> Option<usize> {
        self.hist.shown.get(self.history_cursor).copied()
    }

    pub(crate) fn handle_history_key(&mut self, code: KeyCode) {
        if self.hist.confirm_clear {
            self.hist.confirm_clear = false;
            if matches!(code, KeyCode::Char('y') | KeyCode::Char('Y')) {
                let n = self.history_cache.len();
                for e in &self.history_cache {
                    let k = e.ts.to_be_bytes();
                    let _ = self.kv.delete(TREE_HISTORY, &k);
                    let _ = self.kv.delete(TREE_HISTORY_BODY, &k);
                }
                let _ = self.kv.flush();
                self.history_cache.clear();
                self.hist = HistState::default();
                self.history_cursor = 0;
                self.set_status(format!("history cleared ({n} entries)"), StatusKind::Info);
            }
            return;
        }
        if let Some(q) = self.hist.query.as_mut() {
            match code {
                KeyCode::Esc => {
                    self.hist.query = None;
                }
                KeyCode::Enter => {
                    self.hist.filter = self.hist.query.take().unwrap_or_default();
                }
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Char(c) => q.push(c),
                _ => return,
            }
            self.refilter_history();
            return;
        }
        let len = self.hist.shown.len();
        match code {
            KeyCode::Esc if !self.hist.filter.is_empty() || self.hist.coll.is_some() => {
                self.hist.filter.clear();
                self.hist.coll = None;
                self.refilter_history();
            }
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('\'') => self.close_history(),
            KeyCode::Char('/') => {
                self.hist.query = Some(self.hist.filter.clone());
            }
            KeyCode::Char('f') => {
                let mut colls: Vec<String> = self
                    .history_cache
                    .iter()
                    .filter_map(|e| e.collection.clone())
                    .collect();
                colls.sort();
                colls.dedup();
                self.hist.coll = match &self.hist.coll {
                    None => colls.first().cloned(),
                    Some(c) => colls
                        .iter()
                        .position(|x| x == c)
                        .and_then(|i| colls.get(i + 1).cloned()),
                };
                if colls.is_empty() {
                    self.set_status(
                        "no entry names a collection (sends of saved requests do)".into(),
                        StatusKind::Info,
                    );
                }
                self.refilter_history();
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if len > 0 {
                    self.history_cursor = (self.history_cursor + 1).min(len - 1);
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.history_cursor = self.history_cursor.saturating_sub(1);
            }
            KeyCode::Char('g') | KeyCode::Home => self.history_cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.history_cursor = len.saturating_sub(1),
            KeyCode::Enter | KeyCode::Char('l') => self.load_history_entry(),
            KeyCode::Char('d') => {
                if let Some(i) = self.history_selected() {
                    let key = self.history_cache[i].ts.to_be_bytes();
                    let _ = self.kv.delete(TREE_HISTORY, &key);
                    let _ = self.kv.delete(TREE_HISTORY_BODY, &key);
                    let _ = self.kv.flush();
                    self.history_cache.remove(i);
                    self.hist.hay.remove(i);
                    self.refilter_history();
                }
            }
            KeyCode::Char('X') if !self.history_cache.is_empty() => {
                self.hist.confirm_clear = true;
            }
            _ => {}
        }
    }

    /// `Enter`: the entry's request into the tab (or just its method and
    /// URL, for an entry from before requests were kept) and its response.
    fn load_history_entry(&mut self) {
        let Some(entry) = self
            .history_selected()
            .map(|i| self.history_cache[i].clone())
        else {
            return;
        };
        match &entry.request {
            Some(r) => {
                fill_from_request!(self, r);
            }
            None => {
                if let Some(idx) = METHODS.iter().position(|m| *m == entry.method) {
                    self.method_idx = idx;
                }
                self.url = entry.url.clone();
            }
        }
        self.dirty = true;
        let mut what = format!(
            "loaded {} {} from history",
            entry.method,
            kludge_storage::mask_query(&entry.url)
        );
        if let Some(resp) = &entry.response {
            let body = body_of(&*self.kv, entry.ts);
            let doc = std::sync::Arc::new(crate::response::RespDoc::build(&body, &resp.headers));
            self.resp_view = crate::response::RespView::for_doc(&doc, self.resp_view.full);
            self.response = ResponseState::Done(crate::DoneResponse {
                method: entry.method.clone(),
                url: entry.url.clone(),
                status: entry.status,
                status_text: resp.status_text.clone(),
                headers: resp.headers.clone(),
                size_bytes: entry.size_bytes,
                truncated: resp.body_cut,
                elapsed_ms: entry.elapsed_ms,
                body,
                doc,
                checks: Vec::new(),
                stopped: false,
                history_ts: Some(entry.ts),
            });
            what.push_str(" with its response");
            if resp.body_cut {
                what.push_str(" (body cut at [http] history_body_kb)");
            }
        }
        self.set_status(what, StatusKind::Info);
        self.close_history();
    }

    /// History entries of the live request (same saved request, else the
    /// same method and URL) that kept a response, newest first, at most
    /// `n`.
    pub(crate) fn history_of_request(&self, n: usize, url: &str) -> Vec<HistoryEntry> {
        let name = match self.current {
            Some(SidebarRef::Request { col, req }) => self
                .collections
                .get(col)
                .and_then(|c| Some(format!("{}/{}", c.name, c.requests.get(req)?.name))),
            _ => None,
        };
        let method = METHODS[self.method_idx.min(METHODS.len() - 1)];
        load(&*self.kv)
            .into_iter()
            .filter(|e| e.response.is_some())
            .filter(|e| match &name {
                Some(n) => e.request_name.as_deref() == Some(n.as_str()),
                None => e.method.eq_ignore_ascii_case(method) && e.url == url,
            })
            .take(n)
            .collect()
    }

    pub(crate) fn render_history_overlay(&self, frame: &mut Frame, area: Rect) {
        let w = area.width.saturating_mul(3) / 4;
        let h = area.height.saturating_mul(3) / 4;
        let x = area.x + (area.width.saturating_sub(w)) / 2;
        let y = area.y + (area.height.saturating_sub(h)) / 2;
        let popup = Rect::new(x, y, w, h);
        kludge_tab_api::overlay::clear(frame, popup);
        let dim = Style::default().fg(Color::DarkGray);
        let total = self.history_cache.len();
        let count = if self.hist.shown.len() == total {
            format!("({total}) ")
        } else {
            format!("({} of {total}) ", self.hist.shown.len())
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::LightMagenta))
            .title(Line::from(vec![
                Span::raw(" history "),
                Span::styled(count, dim),
                Span::styled(
                    "/ search  f collection  Enter load  d delete  X clear  q close ",
                    dim.italic(),
                ),
            ]));
        let inner = block.inner(popup);
        frame.render_widget(block, popup);
        if inner.height == 0 {
            return;
        }
        // The search / filter line.
        let mut head: Vec<Span<'static>> = Vec::new();
        if self.hist.confirm_clear {
            head.push(Span::styled(
                format!("clear all {total} entries? y / n"),
                Style::default().fg(Color::LightRed).bold(),
            ));
        } else {
            match &self.hist.query {
                Some(q) => {
                    head.push(Span::styled("/", Style::default().fg(Color::LightCyan)));
                    head.push(Span::raw(q.clone()));
                    head.push(kludge_tab_api::cursor_mark());
                }
                None if !self.hist.filter.is_empty() => {
                    head.push(Span::styled(
                        format!("search: {}", self.hist.filter),
                        Style::default().fg(Color::LightCyan),
                    ));
                }
                None => head.push(Span::styled(
                    "/ searches method, URL, status, date and response bodies",
                    dim,
                )),
            }
            if let Some(c) = &self.hist.coll {
                head.push(Span::styled(
                    format!("   collection: {c}"),
                    Style::default().fg(Color::LightYellow),
                ));
            }
        }
        frame.render_widget(
            Paragraph::new(Line::from(head)),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
        let list = Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1);
        if self.hist.shown.is_empty() {
            let msg = if total == 0 {
                "(no requests in history yet - send one to populate)"
            } else {
                "(nothing matches: Esc clears the search)"
            };
            frame.render_widget(Paragraph::new(Line::styled(msg, dim.italic())), list);
            return;
        }
        let now = crate::now_secs();
        let visible = list.height as usize;
        let cur = self.history_cursor.min(self.hist.shown.len() - 1);
        let start = (cur + 1).saturating_sub(visible.max(1));
        let lines: Vec<Line<'static>> = self
            .hist
            .shown
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(row, &i)| {
                let e = &self.history_cache[i];
                let row_style = if row == cur {
                    Style::default().fg(Color::Black).bg(Color::LightCyan)
                } else {
                    Style::default()
                };
                let status_style = if (200..300).contains(&e.status) {
                    Style::default().fg(Color::LightGreen)
                } else if e.status >= 400 {
                    Style::default().fg(Color::LightRed)
                } else {
                    Style::default().fg(Color::LightYellow)
                };
                let mut spans = vec![
                    Span::styled(
                        format!(" {:>5} ", e.method),
                        Style::default().fg(method_color(&e.method)).bold(),
                    ),
                    Span::styled(format!("{:>3} ", e.status), status_style),
                    Span::styled(format!("{:>5}ms ", e.elapsed_ms), dim),
                    Span::styled(format!("{:>6} ", format_size(e.size_bytes)), dim),
                    Span::styled(format!("{:<8} ", friendly_age(now, e.ts)), dim),
                    Span::styled(
                        kludge_storage::mask_query(&e.url),
                        Style::default().fg(Color::LightYellow),
                    ),
                ];
                if let Some(name) = &e.request_name {
                    spans.push(Span::styled(format!("  [{name}]"), dim.italic()));
                }
                // Found by the full-text index but not in the line: say where.
                if let Some(snip) = self.hist.snippets.get(&e.ts)
                    && !filter_indices(
                        std::slice::from_ref(&self.hist.hay[i]),
                        std::slice::from_ref(e),
                        self.hist.query.as_deref().unwrap_or(&self.hist.filter),
                        None,
                    )
                    .contains(&0)
                {
                    spans.push(Span::styled(format!("  ~ {snip}"), dim.italic()));
                }
                Line::from(spans).style(row_style)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(i: usize) -> HistoryEntry {
        HistoryEntry {
            ts: 1_760_000_000_000_000 + i as i64 * 1_000_000,
            method: if i.is_multiple_of(3) { "POST" } else { "GET" }.into(),
            url: format!("https://api{}.example.com/v1/items/{i}", i % 7),
            status: if i.is_multiple_of(5) { 500 } else { 200 },
            request_name: Some(format!("coll{}/req {i}", i % 4)),
            collection: Some(format!("coll{}", i % 4)),
            ..HistoryEntry::default()
        }
    }

    #[test]
    fn search_takes_every_word_and_the_collection() {
        let es: Vec<HistoryEntry> = (0..30).map(entry).collect();
        let hay: Vec<String> = es.iter().map(hay_of).collect();
        let post_500 = filter_indices(&hay, &es, "post 500", None);
        assert_eq!(post_500, vec![0, 15]);
        assert_eq!(filter_indices(&hay, &es, "API3.EXAMPLE", None).len(), 4);
        assert_eq!(filter_indices(&hay, &es, "", Some("coll1")).len(), 8);
        assert_eq!(filter_indices(&hay, &es, "2025-10", None).len(), 30);
        assert!(filter_indices(&hay, &es, "nope", None).is_empty());
    }

    /// `/` over the real store reaches into the response bodies (the
    /// FTS5 index), a body match showing its snippet; the substring match
    /// over the line still works, and the collection filter holds.
    #[test]
    fn search_reaches_the_bodies_through_the_store() {
        use std::sync::Arc;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let dir = std::env::temp_dir().join(format!("kludge-http-fts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let kv: Arc<dyn kludge_storage::KvStore> = db;
        let mut t = crate::test_support::tab_with_requests(&rt, kv.clone(), 1);
        for (i, body) in [
            (1usize, r#"{"name":"Ada Lovelace"}"#),
            (2, "plain"),
            (3, ""),
        ] {
            let e = entry(i);
            kv.put(
                TREE_HISTORY,
                &e.ts.to_be_bytes(),
                &serde_json::to_vec(&e).unwrap(),
            )
            .unwrap();
            if !body.is_empty() {
                kv.put(TREE_HISTORY_BODY, &e.ts.to_be_bytes(), body.as_bytes())
                    .unwrap();
            }
        }
        t.open_history();
        assert_eq!(t.hist.shown.len(), 3);
        t.hist.query = Some("lovelace".into());
        t.refilter_history();
        let shown: Vec<i64> = t
            .hist
            .shown
            .iter()
            .map(|&i| t.history_cache[i].ts)
            .collect();
        assert_eq!(shown, vec![entry(1).ts], "a body word");
        let s = crate::test_support::screen(&mut t, 160, 30);
        assert!(s.contains("~ {\"name\":\"Ada [Lovelace]\"}"), "{s}");
        t.hist.query = Some("api3".into());
        t.refilter_history();
        assert_eq!(
            t.hist.shown.len(),
            1,
            "the line still matches (api3 = entry 3)"
        );
        t.hist.query = Some("lovel".into());
        t.hist.coll = Some("coll2".into());
        t.refilter_history();
        assert!(t.hist.shown.is_empty(), "the collection filter holds");
        drop(t);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capped_keeps_whole_characters() {
        assert_eq!(capped("hello", 10), "hello");
        assert_eq!(capped("héllo", 2), "h");
        assert_eq!(capped("héllo", 3), "hé");
    }

    /// Measurement: a search over 1024 entries (`cargo test --release
    /// probe_history_search -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn probe_history_search() {
        let es: Vec<HistoryEntry> = (0..1024).map(entry).collect();
        let hay: Vec<String> = es.iter().map(hay_of).collect();
        let mut times = Vec::new();
        for q in ["post", "post 500", "api3 items/1", "coll2 2025", "zzz", "g"] {
            for _ in 0..50 {
                let t = std::time::Instant::now();
                let n = filter_indices(&hay, &es, q, None).len();
                times.push(t.elapsed().as_secs_f64() * 1000.0);
                std::hint::black_box(n);
            }
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let t = std::time::Instant::now();
        let hay2: Vec<String> = es.iter().map(hay_of).collect();
        let build = t.elapsed().as_secs_f64() * 1000.0;
        std::hint::black_box(hay2);
        println!(
            "history search over 1024 entries: median {:.3} ms, max {:.3} ms (hay built once on open: {build:.3} ms)",
            times[times.len() / 2],
            times[times.len() - 1]
        );
    }
}
