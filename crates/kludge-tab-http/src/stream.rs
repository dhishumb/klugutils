//! Streamed responses: an SSE body (`text/event-stream`) or a chunked
//! body with no length that is still arriving after `STREAM_AFTER`.
//!
//! The send worker (`perform_send`) posts `SendMsg::Head` and then a
//! `SendMsg::Chunk` per read, text only up to the last whole UTF-8
//! character; `drain_send` (in `poll`) appends each to the view's
//! `RespDoc` in place (`RespDoc::append`: the new text and its line
//! starts, nothing re-laid out), so a frame costs what a finished
//! response's does - the windowed rows. The cursor follows the tail
//! while it is on the last line. The status line counts the elapsed
//! time (`poll` asks for a redraw every `TICK` while it streams), the
//! bytes and, for SSE, the `data:` lines. `Esc` stops it: the task is
//! aborted and what arrived becomes the response (no post script, no
//! checks). A body that ends by itself is laid out again on the worker
//! (a chunked JSON body comes back pretty) and replaces the stream.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use crate::response::{RespDoc, RespView};
use crate::{DoneResponse, HttpTab, ResponseState, StatusKind, format_size};

/// A chunked body with no length still arriving after this streams.
pub(crate) const STREAM_AFTER: Duration = Duration::from_millis(300);
/// While streaming, `poll` asks for a redraw this often (the counter).
pub(crate) const TICK: Duration = Duration::from_millis(250);

/// `content-type: text/event-stream`.
pub(crate) fn is_event_stream(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("content-type")
            && v.to_ascii_lowercase().contains("text/event-stream")
    })
}

/// The body as it is read on the worker: the bytes kept (up to `limit`),
/// the total and how far the stream has been sent.
pub(crate) struct BodyReader {
    pub bytes: Vec<u8>,
    pub total: usize,
    limit: usize,
    /// Head sent; chunks go out as they are read.
    pub streaming: bool,
    sent: usize,
}

impl BodyReader {
    pub(crate) fn new(limit: usize) -> Self {
        BodyReader {
            bytes: Vec::new(),
            total: 0,
            limit,
            streaming: false,
            sent: 0,
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) {
        self.total += chunk.len();
        let room = self.limit.saturating_sub(self.bytes.len());
        self.bytes
            .extend_from_slice(&chunk[..chunk.len().min(room)]);
    }

    /// The text not sent yet, up to the last whole character.
    pub(crate) fn take_text(&mut self) -> Option<String> {
        let rest = &self.bytes[self.sent..];
        if rest.is_empty() {
            return None;
        }
        let upto = match std::str::from_utf8(rest) {
            Ok(_) => rest.len(),
            // An invalid byte (not a cut character) goes out lossily.
            Err(e) if e.error_len().is_some() => rest.len(),
            Err(e) => e.valid_up_to(),
        };
        if upto == 0 {
            return None;
        }
        let text = String::from_utf8_lossy(&rest[..upto]).into_owned();
        self.sent += upto;
        Some(text)
    }
}

/// A response whose body is arriving.
pub(crate) struct Streaming {
    pub method: String,
    pub url: String,
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub started: Instant,
    pub bytes: usize,
    /// `data:` lines seen (SSE).
    pub events: usize,
    pub sse: bool,
    pub doc: Arc<RespDoc>,
    /// The last time `poll` asked for a redraw for the counter.
    pub ticked: Instant,
}

impl HttpTab {
    /// A streamed response's head arrived.
    pub(crate) fn stream_head(
        &mut self,
        status: u16,
        status_text: String,
        headers: Vec<(String, String)>,
        started: Instant,
    ) {
        let (method, url) = match &self.response {
            ResponseState::Pending { method, url } => (method.clone(), url.clone()),
            _ => (
                crate::METHODS[self.method_idx].to_string(),
                self.url.clone(),
            ),
        };
        let sse = is_event_stream(&headers);
        let doc = Arc::new(RespDoc::empty(if sse { "txt" } else { "json" }));
        self.resp_view = RespView::for_doc(&doc, self.resp_view.full);
        self.set_status(
            format!("streaming {status} {status_text} | Esc stops"),
            StatusKind::Info,
        );
        self.response = ResponseState::Streaming(Streaming {
            method,
            url,
            status,
            status_text,
            headers,
            started,
            bytes: 0,
            events: 0,
            sse,
            doc,
            ticked: Instant::now(),
        });
    }

    /// More of the streamed body: appended in place; the cursor follows
    /// the tail while it is on the last line.
    pub(crate) fn stream_chunk(&mut self, text: &str) {
        let ResponseState::Streaming(s) = &mut self.response else {
            return;
        };
        let at_end = self.resp_view.cursor + 1 >= s.doc.lines();
        let doc = Arc::make_mut(&mut s.doc);
        s.events += doc.append(text);
        s.bytes += text.len();
        if at_end {
            self.resp_view.cursor = s.doc.lines().saturating_sub(1);
        }
    }

    /// `Esc` while streaming: stop the read; what arrived is the response.
    pub(crate) fn stop_stream(&mut self) -> bool {
        if !matches!(self.response, ResponseState::Streaming(_)) {
            return false;
        }
        if let Some(h) = self.send_abort.take() {
            h.abort();
        }
        self.send_rx = None;
        let ResponseState::Streaming(s) = std::mem::take(&mut self.response) else {
            return false;
        };
        let elapsed_ms = s.started.elapsed().as_millis();
        self.set_status(
            format!(
                "stopped after {} ms | {} received",
                elapsed_ms,
                format_size(s.bytes)
            ),
            StatusKind::Info,
        );
        self.response = ResponseState::Done(DoneResponse {
            method: s.method,
            url: s.url,
            status: s.status,
            status_text: s.status_text,
            headers: s.headers,
            body: s.doc.text.clone(),
            truncated: false,
            elapsed_ms,
            size_bytes: s.bytes,
            doc: s.doc,
            checks: Vec::new(),
            stopped: true,
            history_ts: None,
        });
        true
    }

    /// While streaming: whether the counter wants a redraw (every `TICK`).
    pub(crate) fn stream_tick(&mut self) -> bool {
        match &mut self.response {
            ResponseState::Streaming(s) if s.ticked.elapsed() >= TICK => {
                s.ticked = Instant::now();
                true
            }
            _ => false,
        }
    }

    /// The status line of a streaming response.
    pub(crate) fn stream_status_line(s: &Streaming) -> Line<'static> {
        let secs = s.started.elapsed().as_secs_f64();
        let mut spans = vec![
            Span::styled(
                format!(" streaming {} {} ", s.status, s.status_text),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightCyan)
                    .bold(),
            ),
            Span::styled(" | ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("{secs:.1} s"),
                Style::default().fg(Color::LightYellow),
            ),
            Span::styled(" | ", Style::default().fg(Color::DarkGray)),
            Span::styled(format_size(s.bytes), Style::default().fg(Color::LightCyan)),
        ];
        if s.sse {
            spans.push(Span::styled(" | ", Style::default().fg(Color::DarkGray)));
            spans.push(Span::styled(
                format!("{} event(s)", s.events),
                Style::default().fg(Color::LightGreen),
            ));
        }
        spans.push(Span::styled(
            "  Esc stops",
            Style::default().fg(Color::DarkGray),
        ));
        Line::from(spans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The gate: a streamed chunk merged and a frame drawn in <= 1 ms, however
    /// long the stream has run (release):
    /// `CARGO_TARGET_DIR=target/probe cargo test --release -p kludge-tab-http
    /// probe_stream_frames -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_stream_frames() {
        use crate::test_support::{MemKv, tab_with_requests};
        use kludge_tab_api::Tab;
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let kv: std::sync::Arc<dyn kludge_storage::KvStore> = std::sync::Arc::new(MemKv::default());
        let mut t = tab_with_requests(&rt, kv, 1);
        crate::test_support::keys(&mut t, "j\n]]");
        t.stream_head(
            200,
            "OK".into(),
            vec![("content-type".into(), "text/event-stream".into())],
            Instant::now(),
        );
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 60)).unwrap();
        let event = |i: usize| {
            format!(
                "id: {i}\nevent: tick\ndata: {{\"n\":{i},\"payload\":\"{}\"}}\n\n",
                "x".repeat(120)
            )
        };
        let frames = 20_000usize;
        let mut worst = Duration::ZERO;
        let t0 = Instant::now();
        for i in 0..frames {
            let f0 = Instant::now();
            t.stream_chunk(&event(i));
            term.draw(|f| t.render(f, f.area())).unwrap();
            worst = worst.max(f0.elapsed());
        }
        let per = t0.elapsed() / frames as u32;
        let ResponseState::Streaming(s) = &t.response else {
            panic!("streaming")
        };
        let (bytes, events, lines) = (s.bytes, s.events, s.doc.lines());
        assert!(t.resp_view.built.get() <= t.resp_view.height);
        println!(
            "probe stream: {frames} SSE events, {} KB, {lines} lines, {events} data lines\n\
             chunk + frame (mean)  {per:?}  [gate <= 1 ms]\n\
             chunk + frame (worst) {worst:?}",
            bytes / 1024
        );
        assert!(per.as_micros() <= 1000, "{per:?}");
    }

    #[test]
    fn the_reader_sends_whole_characters_only() {
        let mut r = BodyReader::new(1024);
        let text = "data: h\u{e9}llo\n";
        let b = text.as_bytes();
        let cut = b.iter().position(|&x| x == 0xC3).unwrap() + 1;
        r.push(&b[..cut]);
        assert_eq!(r.take_text().as_deref(), Some("data: h"));
        assert_eq!(r.take_text(), None);
        r.push(&b[cut..]);
        assert_eq!(r.take_text().as_deref(), Some("\u{e9}llo\n"));
        let mut small = BodyReader::new(4);
        small.push(b"abcdef");
        assert_eq!((small.bytes.len(), small.total), (4, 6));
    }
}
