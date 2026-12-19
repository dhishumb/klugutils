//! A ratatui [`Backend`] that emits frames instead of writing to a tty.
//!
//! The server owns one `Terminal<WireBackend>` per attached session.
//! ratatui's `Terminal` already double-buffers and diffs, so each
//! `draw()` hands us only the cells that actually changed; we batch
//! those and ship one [`ServerMsg::Frame`] per `flush()`.

use std::convert::Infallible;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};

use crate::cell::WireCell;
use crate::frame_queue::FrameSink;
use crate::proto::ServerMsg;

/// Renders a session's frames into [`ServerMsg`]s on a channel.
///
/// Dropping the receiving end is not an error here: a client can vanish
/// mid-render, and a session that outlives its client must keep
/// running (that is the whole point of detach/re-attach). Sends are
/// therefore best-effort.
pub struct WireBackend {
    size: Size,
    cursor: Position,
    cursor_visible: bool,
    /// Cells accumulated since the last `flush`.
    pending: Vec<(u16, u16, WireCell)>,
    /// The cursor state the client was last sent (`None` after a
    /// `clear`: send it again). A draw that only moves the cursor - a
    /// `Left` in an input, now that inputs use the real cursor - changes
    /// no cell, and must still reach the client.
    sent_cursor: Option<(Position, bool)>,
    /// The session's outbound stream: a bounded [`crate::frame_queue`]
    /// in the server, a plain channel in tests.
    out: Box<dyn FrameSink>,
}

impl WireBackend {
    pub fn new(cols: u16, rows: u16, out: impl FrameSink + 'static) -> Self {
        Self {
            size: Size {
                width: cols,
                height: rows,
            },
            cursor: Position::ORIGIN,
            cursor_visible: true,
            pending: Vec::new(),
            sent_cursor: Some((Position::ORIGIN, true)),
            out: Box::new(out),
        }
    }

    /// Record a new terminal size after the client reported a resize.
    ///
    /// The caller is responsible for following this with a full
    /// repaint (`Terminal::clear` plus a [`ServerMsg::Redraw`]) —
    /// diffing against a buffer sized for the old geometry would leave
    /// debris on the client's screen.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.size = Size {
            width: cols,
            height: rows,
        };
    }

    /// Push a message onto the session's outbound stream directly,
    /// outside the render path — used for `RunOnClient`, which is a
    /// server-to-client request rather than a frame.
    ///
    /// Best-effort, like every other send here: a detached session has
    /// no client to receive it.
    pub fn send(&self, msg: ServerMsg) {
        self.out.send_msg(msg);
    }
}

impl Backend for WireBackend {
    // Sends are best-effort and every other operation is infallible, so
    // there is no error this backend can raise.
    type Error = Infallible;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.pending
            .extend(content.map(|(x, y, cell)| (x, y, WireCell::from(cell))));
        Ok(())
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.cursor_visible = false;
        Ok(())
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.cursor_visible = true;
        Ok(())
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        Ok(self.cursor)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        self.cursor = position.into();
        Ok(())
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        self.pending.clear();
        self.sent_cursor = None;
        self.out.send_msg(ServerMsg::Redraw);
        Ok(())
    }

    fn clear_region(&mut self, _clear_type: ClearType) -> Result<(), Self::Error> {
        // Partial clears would need their own wire message. Nothing in
        // kludge issues one today, and a full repaint is always a
        // correct (if heavier) answer, so fall back to that rather than
        // silently dropping the request.
        self.clear()
    }

    fn size(&self) -> Result<Size, Self::Error> {
        Ok(self.size)
    }

    fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
        Ok(WindowSize {
            columns_rows: self.size,
            // Pixel geometry belongs to the client's tty. Image layout
            // uses the `Picker` built from `TermCaps::font_size`
            // instead, so reporting zero here is accurate rather than
            // merely convenient.
            pixels: Size {
                width: 0,
                height: 0,
            },
        })
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        let cursor = (self.cursor, self.cursor_visible);
        if self.pending.is_empty() && self.sent_cursor == Some(cursor) {
            return Ok(());
        }
        self.sent_cursor = Some(cursor);
        let cells = std::mem::take(&mut self.pending);
        self.out.send_msg(ServerMsg::Frame {
            cells,
            cursor: Some((self.cursor.x, self.cursor.y)),
            cursor_visible: self.cursor_visible,
            // The backend only ever sees ratatui's diff, which has
            // already dropped skip cells. The session scans the full
            // buffer after each draw and sends the skip map as a
            // follow-up frame via `send`.
            skip: Vec::new(),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use ratatui::Terminal;
    use ratatui::style::{Color, Style};
    use ratatui::text::Line;
    use ratatui::widgets::Paragraph;

    use super::*;

    /// Render the same widget through `WireBackend` and through
    /// ratatui's own `TestBackend`, then check the cells the wire
    /// produced rebuild the reference buffer exactly.
    #[test]
    fn wire_frames_reproduce_the_reference_buffer() {
        let widget = || {
            Paragraph::new(Line::from("hi ▲").style(Style::default().fg(Color::Rgb(1, 2, 3))))
        };

        let mut reference = Terminal::new(ratatui::backend::TestBackend::new(10, 2)).unwrap();
        reference
            .draw(|f| f.render_widget(widget(), f.area()))
            .unwrap();

        let (tx, rx) = mpsc::channel();
        let mut wire = Terminal::new(WireBackend::new(10, 2, tx)).unwrap();
        wire.draw(|f| f.render_widget(widget(), f.area())).unwrap();

        // Replay every frame onto a blank buffer, the way a client does.
        let mut painted = ratatui::buffer::Buffer::empty(reference.backend().buffer().area);
        let mut frames = 0;
        while let Ok(msg) = rx.try_recv() {
            if let ServerMsg::Frame { cells, .. } = msg {
                frames += 1;
                for (x, y, c) in cells {
                    painted[(x, y)] = c.to_cell();
                }
            }
        }
        assert!(frames > 0, "expected at least one frame");
        assert_eq!(&painted, reference.backend().buffer());
    }

    /// The image path at the wire level. ratatui's diff drops cells
    /// marked `skip` before `Backend::draw` ever sees them, so the
    /// frame a draw produces cannot carry them — the session has to scan
    /// the buffer and send them itself. Without that the client paints
    /// blanks over the image.
    #[test]
    fn skip_cells_are_absent_from_the_draw_and_sent_separately() {
        let (tx, rx) = mpsc::channel();
        let mut terminal = Terminal::new(WireBackend::new(6, 2, tx)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                // An "image": the anchor carries the escape sequence,
                // the cells it covers are marked skip.
                buf[(0, 0)].set_symbol("\x1b_Gpayload\x1b\\");
                for x in 1..4 {
                    buf[(x, 0)].set_skip(true);
                }
            })
            .unwrap();

        let ServerMsg::Frame { cells, skip, .. } = rx.try_recv().expect("a frame") else {
            panic!("expected a frame");
        };
        assert!(
            cells.iter().any(|(x, y, c)| *x == 0 && *y == 0 && c.symbol.starts_with('\x1b')),
            "the anchor escape must travel"
        );
        assert!(
            cells.iter().all(|(x, y, _)| !(*y == 0 && (1..4).contains(x))),
            "the diff must have dropped the covered cells: {cells:?}"
        );
        assert!(skip.is_empty(), "a draw's own frame carries no skip map");

        // What the session does: scan inside the draw closure. A
        // post-draw scan of `current_buffer_mut` would find nothing —
        // `draw` swaps and resets that buffer on the way out — so this
        // second draw scans `frame.buffer_mut` directly, the way
        // session.rs does.
        let mut found = Vec::new();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                buf[(0, 0)].set_symbol("\x1b_Gpayload\x1b\\");
                for x in 1..4u16 {
                    buf[(x, 0)].set_skip(true);
                }
                for x in 0..6u16 {
                    if buf[(x, 0)].skip {
                        found.push((x, 0));
                    }
                }
            })
            .unwrap();
        // Drain the frame that second draw produced.
        let _ = rx.try_recv();
        assert_eq!(found, vec![(1, 0), (2, 0), (3, 0)]);
        terminal.backend_mut().send(ServerMsg::Frame {
            cells: Vec::new(),
            cursor: None,
            cursor_visible: true,
            skip: found.clone(),
        });
        let ServerMsg::Frame { cells, skip, .. } = rx.try_recv().expect("skip frame") else {
            panic!("expected a frame");
        };
        assert!(cells.is_empty());
        assert_eq!(skip, found);
    }

    #[test]
    fn flush_without_changes_sends_nothing() {
        let (tx, rx) = mpsc::channel();
        let mut backend = WireBackend::new(4, 1, tx);
        backend.flush().unwrap();
        assert!(rx.try_recv().is_err(), "empty flush should not send");
    }

    /// Inputs draw the real cursor now: moving it changes no cell, so a
    /// cursor-only change must still be sent - and only once.
    #[test]
    fn a_cursor_move_alone_is_sent_once() {
        let (tx, rx) = mpsc::channel();
        let mut t = Terminal::new(WireBackend::new(6, 2, tx)).unwrap();
        let draw = |t: &mut Terminal<WireBackend>, at: Option<(u16, u16)>| {
            t.draw(|f| {
                f.render_widget(Paragraph::new("abc"), f.area());
                if let Some(p) = at {
                    f.set_cursor_position(p);
                }
            })
            .unwrap();
        };
        draw(&mut t, Some((3, 0)));
        let Ok(ServerMsg::Frame {
            cursor,
            cursor_visible,
            ..
        }) = rx.try_recv()
        else {
            panic!("first frame");
        };
        assert_eq!((cursor, cursor_visible), (Some((3, 0)), true));
        draw(&mut t, Some((1, 0)));
        let Ok(ServerMsg::Frame {
            cells,
            cursor,
            cursor_visible,
            ..
        }) = rx.try_recv()
        else {
            panic!("a cursor-only frame");
        };
        assert!(cells.is_empty());
        assert_eq!((cursor, cursor_visible), (Some((1, 0)), true));
        draw(&mut t, Some((1, 0)));
        assert!(rx.try_recv().is_err(), "nothing changed: nothing sent");
        draw(&mut t, None);
        let Ok(ServerMsg::Frame { cursor_visible, .. }) = rx.try_recv() else {
            panic!("the hide must travel");
        };
        assert!(!cursor_visible);
    }

    #[test]
    fn clear_requests_a_full_repaint() {
        let (tx, rx) = mpsc::channel();
        let mut backend = WireBackend::new(4, 1, tx);
        backend.clear().unwrap();
        assert!(matches!(rx.try_recv(), Ok(ServerMsg::Redraw)));
    }
}
