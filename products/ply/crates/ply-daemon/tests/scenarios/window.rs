//! A stand-in window: what `ply`'s window says to plyd, over the scratch
//! socket, without drawing anything. It says `Hello` with this
//! workspace's exact version (a mismatch makes plyd persist and exit),
//! attaches at a size, and keeps what plyd tells it - the layout, each
//! pane's size and output, marks, notices, raises, ended sessions - for
//! a scenario to wait on.

use ply_protocol::{
    ClientMsg, Hello, LayoutSnapshot, Notice, PROTOCOL_VERSION, PaneId, PaneMark, ServerMsg,
    TreeNode,
};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::common::{Ply, REACT};

/// What a window has been told so far.
#[derive(Default, Debug)]
pub struct Heard {
    pub session: Option<String>,
    pub layout: Option<LayoutSnapshot>,
    /// Each pane's size as plyd last resized it: (rows, cols).
    pub sizes: HashMap<PaneId, (u16, u16)>,
    /// Each pane's output, its replay included.
    pub output: HashMap<PaneId, Vec<u8>>,
    pub notices: Vec<Notice>,
    pub marks: Vec<PaneMark>,
    pub raised: usize,
    pub deleted: Vec<String>,
    /// `Sessions` replies: a request on the window's own connection, to
    /// know that what it sent before (`WindowFocus`) was handled.
    pub replies: usize,
    pub errors: Vec<String>,
    pub closed: bool,
}

impl Heard {
    pub fn text(&self, pane: u64) -> String {
        self.output
            .get(&PaneId(pane))
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default()
    }

    /// The active tab and its focused pane.
    pub fn front(&self) -> Option<(usize, u64)> {
        let l = self.layout.as_ref()?;
        Some((l.active, l.focused.0))
    }

    /// Each tab's panes, in tree order.
    pub fn tabs(&self) -> Vec<Vec<u64>> {
        self.layout
            .as_ref()
            .map(|l| l.windows.iter().map(|w| leaves(&w.tree)).collect())
            .unwrap_or_default()
    }

    pub fn notices_for(&self, pane: u64) -> usize {
        self.notices.iter().filter(|n| n.pane.0 == pane).count()
    }
}

/// The panes of a tree, left to right / top to bottom.
pub fn leaves(t: &TreeNode) -> Vec<u64> {
    match t {
        TreeNode::Leaf(p) => vec![p.0],
        TreeNode::Split { a, b, .. } => {
            let mut v = leaves(a);
            v.extend(leaves(b));
            v
        }
        TreeNode::Stack { panes, .. } => panes.iter().map(|p| p.0).collect(),
    }
}

type Shared = Arc<(Mutex<Heard>, Condvar)>;

pub struct Window {
    stream: UnixStream,
    heard: Shared,
    reader: Option<std::thread::JoinHandle<()>>,
    pub name: String,
}

impl Window {
    /// Attach to `session` (made when missing, with a shell) at `cols` x
    /// `rows`, and wait for `Attached`.
    #[track_caller]
    pub fn attach(p: &Ply, session: &str, cols: u16, rows: u16) -> Window {
        let mut stream = UnixStream::connect(&p.sock).expect("connect to plyd");
        write(
            &mut stream,
            &ClientMsg::Hello(Hello {
                version: env!("CARGO_PKG_VERSION").into(),
                protocol_version: PROTOCOL_VERSION,
            }),
        );
        match read(&mut stream) {
            Some(ServerMsg::Hello(_)) => {}
            other => panic!("plyd answered the window's Hello with {other:?}"),
        }
        write(
            &mut stream,
            &ClientMsg::Attach {
                session: session.into(),
                cols,
                rows,
            },
        );
        let heard: Shared = Arc::default();
        let mut r = stream.try_clone().expect("clone the window's socket");
        let h = heard.clone();
        let reader = std::thread::spawn(move || {
            loop {
                let msg = read(&mut r);
                let (m, cv) = &*h;
                let mut s = m.lock().unwrap_or_else(|e| e.into_inner());
                match msg {
                    None => {
                        s.closed = true;
                        cv.notify_all();
                        return;
                    }
                    Some(msg) => hear(&mut s, msg),
                }
                cv.notify_all();
            }
        });
        let w = Window {
            stream,
            heard,
            reader: Some(reader),
            name: session.into(),
        };
        w.wait("Attached", REACT, |h| h.session.is_some().then_some(()));
        w
    }

    pub fn send(&self, msg: &ClientMsg) {
        let mut s = &self.stream;
        s.write_all(&ply_protocol::encode(msg).expect("encode"))
            .expect("write to plyd");
    }

    /// Say the window gained or lost the keyboard, and wait until plyd
    /// has taken it (it has no reply; a request after it does).
    pub fn focus(&self, focused: bool) {
        self.send(&ClientMsg::WindowFocus { focused });
        self.sync();
    }

    /// Wait until plyd has handled everything sent so far.
    pub fn sync(&self) {
        let n = self.heard(|h| h.replies);
        self.send(&ClientMsg::ListSessions);
        self.wait("the window's request answered", REACT, |h| {
            (h.replies > n).then_some(())
        });
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        self.send(&ClientMsg::ResizeWindow { cols, rows });
    }

    /// Read what has been heard.
    pub fn heard<T>(&self, f: impl FnOnce(&Heard) -> T) -> T {
        let s = self.heard.0.lock().unwrap_or_else(|e| e.into_inner());
        f(&s)
    }

    /// Wait until `f` picks something out of what has been heard.
    #[track_caller]
    pub fn wait<T>(
        &self,
        what: &str,
        timeout: Duration,
        mut f: impl FnMut(&Heard) -> Option<T>,
    ) -> T {
        let (m, cv) = &*self.heard;
        let deadline = Instant::now() + timeout;
        let mut s = m.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(t) = f(&s) {
                return t;
            }
            let now = Instant::now();
            if now >= deadline || s.closed {
                panic!(
                    "[window on {}] never heard: {what}{}\nlayout tabs {:?}, front {:?}, sizes {:?}, notices {:?}, marks {:?}, deleted {:?}, errors {:?}",
                    self.name,
                    if s.closed { " (plyd hung up)" } else { "" },
                    s.tabs(),
                    s.front(),
                    s.sizes,
                    s.notices,
                    s.marks,
                    s.deleted,
                    s.errors,
                );
            }
            s = cv
                .wait_timeout(s, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Wait for `text` in a pane's output.
    #[track_caller]
    pub fn wait_text(&self, pane: u64, text: &str) {
        self.wait(&format!("{text:?} in pane {pane}"), REACT, |h| {
            h.text(pane).contains(text).then_some(())
        });
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

fn hear(s: &mut Heard, msg: ServerMsg) {
    match msg {
        ServerMsg::Attached { session, layout } => {
            s.session = Some(session);
            s.layout = Some(layout);
        }
        ServerMsg::Layout(l) => s.layout = Some(l),
        ServerMsg::PaneResized { pane, rows, cols } => {
            s.sizes.insert(pane, (rows, cols));
        }
        ServerMsg::PaneReplay { pane, bytes } | ServerMsg::PaneOutput { pane, bytes } => {
            s.output.entry(pane).or_default().extend_from_slice(&bytes)
        }
        ServerMsg::Notice(n) => s.notices.push(n),
        ServerMsg::Marks(m) => s.marks = m,
        ServerMsg::Raise => s.raised += 1,
        ServerMsg::SessionDeleted { name } => s.deleted.push(name),
        ServerMsg::Sessions(_) => s.replies += 1,
        ServerMsg::Error(e) => s.errors.push(e),
        _ => {}
    }
}

fn write(s: &mut UnixStream, msg: &ClientMsg) {
    s.write_all(&ply_protocol::encode(msg).expect("encode"))
        .expect("write to plyd");
}

/// One frame (a 4-byte big-endian length, then postcard); `None` when
/// plyd hung up.
fn read(s: &mut UnixStream) -> Option<ServerMsg> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len).ok()?;
    let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
    s.read_exact(&mut body).ok()?;
    Some(ply_protocol::decode(&body).expect("a ServerMsg plyd sent"))
}
