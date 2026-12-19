//! A stand-in Ply window (as Ply's own scenarios have one): what `ply`'s
//! window says to the scratch plyd, over its socket, drawing nothing. It
//! says `Hello` with the scratch plyd's own version (a mismatch makes
//! plyd persist and exit), attaches to a session and says when it gains
//! the keyboard (`WindowFocus`, Ply 3.29.0's `focused_at`), so "the Ply
//! window focused last" (Pluck 3.54.0) is plyd's real answer.

use ply_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::common::{REACT, Sc, wait_for};

pub struct Window {
    stream: UnixStream,
    /// `Sessions` replies so far: a request after `WindowFocus` answered
    /// means plyd has handled it.
    replies: Arc<AtomicUsize>,
    attached: Arc<Mutex<Option<String>>>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Window {
    /// Attach to `session` (made when missing, with a shell) and wait for
    /// `Attached`; then gain the keyboard.
    #[track_caller]
    pub fn open(sc: &Sc, session: &str) -> Window {
        let version = sc.ply(&["--version"]).stdout;
        let version = version
            .split_whitespace()
            .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))
            .expect("ply --version says a version")
            .to_string();
        let mut stream = UnixStream::connect(sc.path("run/ply/sock")).expect("connect to plyd");
        write(
            &mut stream,
            &ClientMsg::Hello(Hello {
                version,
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
                cols: 120,
                rows: 40,
            },
        );
        let replies = Arc::new(AtomicUsize::new(0));
        let attached = Arc::new(Mutex::new(None));
        let mut r = stream.try_clone().expect("clone the window's socket");
        let (rp, at) = (replies.clone(), attached.clone());
        let reader = std::thread::spawn(move || {
            while let Some(msg) = read(&mut r) {
                match msg {
                    ServerMsg::Attached { session, .. } => {
                        *at.lock().unwrap_or_else(|e| e.into_inner()) = Some(session)
                    }
                    ServerMsg::Sessions(_) => {
                        rp.fetch_add(1, Ordering::SeqCst);
                    }
                    _ => {}
                }
            }
        });
        let w = Window {
            stream,
            replies,
            attached,
            reader: Some(reader),
        };
        wait_for("the stand-in window attached", REACT, || {
            w.attached
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
        });
        w.focus(true);
        w
    }

    /// Say the window gained or lost the keyboard, and wait until plyd
    /// has taken it.
    pub fn focus(&self, focused: bool) {
        let n = self.replies.load(Ordering::SeqCst);
        self.send(&ClientMsg::WindowFocus { focused });
        self.send(&ClientMsg::ListSessions);
        wait_for("plyd to take the window's focus", REACT, || {
            self.replies.load(Ordering::SeqCst) > n
        });
    }

    fn send(&self, msg: &ClientMsg) {
        let mut s = &self.stream;
        s.write_all(&ply_protocol::encode(msg).expect("encode"))
            .expect("write to plyd");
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

fn write(s: &mut UnixStream, msg: &ClientMsg) {
    s.write_all(&ply_protocol::encode(msg).expect("encode"))
        .expect("write to plyd");
}

/// One frame (a 4-byte big-endian length, then postcard); `None` when
/// plyd hung up or sent what this build cannot read.
fn read(s: &mut UnixStream) -> Option<ServerMsg> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len).ok()?;
    let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
    s.read_exact(&mut body).ok()?;
    ply_protocol::decode(&body).ok()
}
