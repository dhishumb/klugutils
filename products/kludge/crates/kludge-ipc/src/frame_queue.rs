//! A session's outbound stream, bounded.
//!
//! The session thread renders into a [`WireBackend`](crate::WireBackend)
//! and a writer thread drains this queue onto the client's socket. A
//! client that stops reading (a stopped process, a stalled link) blocks
//! the writer while the session keeps rendering; an unbounded channel
//! then held every frame drawn since, without end.
//!
//! The queue holds at most [`MAX_FRAMES`] frames or [`MAX_CELLS`] cells.
//! Past either, the newest picture wins: every queued [`ServerMsg::Frame`]
//! and [`ServerMsg::Redraw`] is dropped, every other message keeps its
//! place, and the queue asks for a full repaint ([`FrameSender::take_repaint`]).
//! Until a `Redraw` comes in, frames are refused: a frame is a diff
//! against what the client was sent, and the client never got the
//! dropped ones. The session answers with `Terminal::clear` (which sends
//! the `Redraw`) and a full draw, so what reaches the client is: the
//! messages it had queued, in order, then `Redraw`, then a whole frame -
//! the same screen it would have had.

use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};

use crate::proto::ServerMsg;

/// Frames a session may have queued for its client.
pub const MAX_FRAMES: usize = 64;
/// Cells (changed plus skip) those frames may hold.
pub const MAX_CELLS: usize = 256 * 1024;

/// Where a [`WireBackend`](crate::WireBackend) puts what it renders.
pub trait FrameSink: Send {
    /// Queue `msg` for the client; best-effort (a detached session has
    /// no client).
    fn send_msg(&self, msg: ServerMsg);
}

impl FrameSink for Sender<ServerMsg> {
    fn send_msg(&self, msg: ServerMsg) {
        let _ = self.send(msg);
    }
}

#[derive(Default)]
struct State {
    msgs: VecDeque<ServerMsg>,
    frames: usize,
    cells: usize,
    /// Frames were dropped: refuse frames until a `Redraw`.
    awaiting_redraw: bool,
    /// The session owes a full repaint (taken by `take_repaint`).
    repaint: bool,
    /// The sender is gone: the receiver ends once the queue is empty.
    closed: bool,
    /// Times the queue coalesced (for the log and the tests).
    coalesced: u64,
}

struct Shared {
    state: Mutex<State>,
    ready: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The session's end of the queue.
pub struct FrameSender {
    shared: Arc<Shared>,
}

/// The writer's end of the queue.
pub struct FrameReceiver {
    shared: Arc<Shared>,
}

/// A bounded, coalescing queue (see the module doc).
pub fn channel() -> (FrameSender, FrameReceiver) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State::default()),
        ready: Condvar::new(),
    });
    (
        FrameSender {
            shared: shared.clone(),
        },
        FrameReceiver { shared },
    )
}

fn cells_of(msg: &ServerMsg) -> usize {
    match msg {
        ServerMsg::Frame { cells, skip, .. } => cells.len() + skip.len(),
        _ => 0,
    }
}

impl FrameSender {
    /// A handle on the repaint flag, for the session loop.
    pub fn repaint_handle(&self) -> RepaintHandle {
        RepaintHandle {
            shared: self.shared.clone(),
        }
    }
}

impl FrameSink for FrameSender {
    fn send_msg(&self, msg: ServerMsg) {
        let mut st = self.shared.lock();
        match msg {
            ServerMsg::Frame { .. } if st.awaiting_redraw => return,
            ServerMsg::Redraw => st.awaiting_redraw = false,
            _ => {}
        }
        if matches!(msg, ServerMsg::Frame { .. }) {
            st.frames += 1;
            st.cells += cells_of(&msg);
        }
        st.msgs.push_back(msg);
        if st.frames > MAX_FRAMES || st.cells > MAX_CELLS {
            st.msgs
                .retain(|m| !matches!(m, ServerMsg::Frame { .. } | ServerMsg::Redraw));
            st.frames = 0;
            st.cells = 0;
            st.awaiting_redraw = true;
            st.repaint = true;
            st.coalesced += 1;
        }
        drop(st);
        self.shared.ready.notify_one();
    }
}

impl Drop for FrameSender {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.ready.notify_all();
    }
}

/// The session's view of the repaint flag.
#[derive(Clone)]
pub struct RepaintHandle {
    shared: Arc<Shared>,
}

impl RepaintHandle {
    /// True once after the queue dropped frames: the session must
    /// `Terminal::clear` and draw everything.
    pub fn take_repaint(&self) -> bool {
        std::mem::take(&mut self.shared.lock().repaint)
    }

    /// Times the queue coalesced so far.
    pub fn coalesced(&self) -> u64 {
        self.shared.lock().coalesced
    }

    /// Messages queued now.
    pub fn queued(&self) -> usize {
        self.shared.lock().msgs.len()
    }
}

impl FrameReceiver {
    /// The next message, waiting for one; `None` once the sender is gone
    /// and the queue is empty.
    pub fn recv(&self) -> Option<ServerMsg> {
        let mut st = self.shared.lock();
        loop {
            if let Some(m) = st.msgs.pop_front() {
                if matches!(m, ServerMsg::Frame { .. }) {
                    st.frames -= 1;
                    st.cells -= cells_of(&m);
                }
                return Some(m);
            }
            if st.closed {
                return None;
            }
            st = self
                .shared
                .ready
                .wait(st)
                .unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The next message if one is queued.
    pub fn try_recv(&self) -> Option<ServerMsg> {
        let mut st = self.shared.lock();
        let m = st.msgs.pop_front()?;
        if matches!(m, ServerMsg::Frame { .. }) {
            st.frames -= 1;
            st.cells -= cells_of(&m);
        }
        Some(m)
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::widgets::Paragraph;

    use super::*;
    use crate::WireBackend;
    use crate::proto::{ClientOp, SessionId};

    fn frame(n: usize) -> ServerMsg {
        ServerMsg::Frame {
            cells: (0..n)
                .map(|i| {
                    (
                        i as u16,
                        0,
                        crate::WireCell::from(&ratatui::buffer::Cell::new("x")),
                    )
                })
                .collect(),
            cursor: None,
            cursor_visible: true,
            skip: Vec::new(),
        }
    }

    fn switch(id: SessionId) -> ServerMsg {
        ServerMsg::SwitchTo { id }
    }

    fn kind(m: &ServerMsg) -> String {
        match m {
            ServerMsg::Frame { cells, .. } => format!("F{}", cells.len()),
            ServerMsg::Redraw => "R".into(),
            ServerMsg::SwitchTo { id } => format!("S{id}"),
            ServerMsg::RunOnClient { id, .. } => format!("O{id}"),
            _ => "?".into(),
        }
    }

    fn drain(rx: &FrameReceiver) -> Vec<String> {
        std::iter::from_fn(|| rx.try_recv())
            .map(|m| kind(&m))
            .collect()
    }

    /// Under the bound it is a plain FIFO: every message, in order.
    #[test]
    fn under_the_bound_every_message_keeps_its_order() {
        let (tx, rx) = channel();
        tx.send_msg(frame(1));
        tx.send_msg(switch(7));
        tx.send_msg(ServerMsg::Redraw);
        tx.send_msg(frame(2));
        tx.send_msg(ServerMsg::RunOnClient {
            id: 3,
            op: ClientOp::ShellSuspend {
                shell: "sh".into(),
                cwd: "/".into(),
                env: Vec::new(),
            },
        });
        tx.send_msg(frame(3));
        assert_eq!(drain(&rx), ["F1", "S7", "R", "F2", "O3", "F3"]);
        assert!(!tx.repaint_handle().take_repaint());
    }

    /// Past the bound the frames go, the rest keeps its order, frames
    /// are refused until a `Redraw`, and a repaint is asked for once.
    #[test]
    fn past_the_bound_frames_coalesce_and_the_rest_keeps_its_order() {
        let (tx, rx) = channel();
        let repaint = tx.repaint_handle();
        tx.send_msg(switch(1));
        for _ in 0..MAX_FRAMES / 2 {
            tx.send_msg(frame(1));
        }
        tx.send_msg(ServerMsg::Redraw);
        tx.send_msg(switch(2));
        for _ in 0..MAX_FRAMES {
            tx.send_msg(frame(1));
        }
        assert_eq!(repaint.queued(), 2, "only the two switches are left");
        assert!(repaint.take_repaint());
        assert!(!repaint.take_repaint(), "asked once");
        tx.send_msg(frame(9));
        tx.send_msg(switch(3));
        assert_eq!(repaint.queued(), 3, "a frame before the Redraw is refused");
        tx.send_msg(ServerMsg::Redraw);
        tx.send_msg(frame(5));
        assert_eq!(drain(&rx), ["S1", "S2", "S3", "R", "F5"]);
        assert_eq!(repaint.coalesced(), 1);
    }

    /// The cell bound trips on a few big frames, not only on many.
    #[test]
    fn the_cell_bound_holds() {
        let (tx, _rx) = channel();
        let repaint = tx.repaint_handle();
        for _ in 0..(MAX_CELLS / 50_000 + 1) {
            tx.send_msg(frame(50_000));
        }
        assert!(repaint.take_repaint());
        assert_eq!(repaint.queued(), 0);
    }

    /// The whole path: a session draws 500 changing frames to a client
    /// that reads nothing; the queue stays bounded; the session answers
    /// the repaint as `WireFrontend` does; the client then reads
    /// everything and its mirror is exactly the last picture.
    #[test]
    fn a_stalled_client_ends_with_the_last_picture() {
        let (tx, rx) = channel();
        let repaint = tx.repaint_handle();
        let (w, h) = (40u16, 6u16);
        let mut term = Terminal::new(WireBackend::new(w, h, tx)).unwrap();
        let text = |i: usize| format!("frame {i}\n{}", "#".repeat(i % 37));
        let mut most = 0;
        for i in 0..500 {
            if repaint.take_repaint() {
                term.clear().unwrap();
            }
            term.draw(|f| f.render_widget(Paragraph::new(text(i)), f.area()))
                .unwrap();
            most = most.max(repaint.queued());
        }
        assert!(most <= MAX_FRAMES + 1, "queued at most {most}");
        assert!(repaint.coalesced() > 0);
        // The session's next loop: answer a pending repaint, draw again.
        if repaint.take_repaint() {
            term.clear().unwrap();
        }
        term.draw(|f| f.render_widget(Paragraph::new(text(499)), f.area()))
            .unwrap();
        let area = Rect::new(0, 0, w, h);
        let mut mirror = Buffer::empty(area);
        while let Some(m) = rx.try_recv() {
            match m {
                ServerMsg::Redraw => mirror = Buffer::empty(area),
                ServerMsg::Frame { cells, .. } => {
                    for (x, y, c) in cells {
                        mirror[(x, y)] = c.to_cell();
                    }
                }
                _ => {}
            }
        }
        let mut want = Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        want.draw(|f| f.render_widget(Paragraph::new(text(499)), f.area()))
            .unwrap();
        assert_eq!(&mirror, want.backend().buffer());
    }

    /// The receiver ends once the sender is gone and the queue is empty.
    #[test]
    fn the_receiver_ends_with_the_sender() {
        let (tx, rx) = channel();
        tx.send_msg(switch(4));
        drop(tx);
        assert_eq!(rx.recv().map(|m| kind(&m)), Some("S4".into()));
        assert!(rx.recv().is_none());
    }
}
