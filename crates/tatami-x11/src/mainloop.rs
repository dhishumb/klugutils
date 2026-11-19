//! The main loop: one `poll` over the X socket and a wake pipe, with one
//! timer as its timeout. Same shape as the macOS run loop (`on_wake`,
//! `on_timer`, `set_timer`, `perform`, `stop`), so the daemon is written
//! once. All callbacks run on the thread that calls `run`; the waker is
//! the only piece that crosses threads, and it only writes a byte.

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use rustix::event::{PollFd, PollFlags, Timespec, poll};

type Slot = RefCell<Option<Box<dyn FnMut()>>>;

struct Inner {
    on_wake: Slot,
    on_timer: Slot,
    /// Called before every sleep: the X connection buffers events while
    /// it waits for a reply, so "the socket is quiet" does not mean "no
    /// events"; the source drains its buffer and flushes its requests.
    source: Slot,
    source_fd: RefCell<Option<OwnedFd>>,
    /// The source's own deadline (a toast to take down): the loop wakes
    /// for it and the source's pump does the rest.
    source_due: Cell<Option<Instant>>,
    queue: RefCell<Vec<Box<dyn FnOnce()>>>,
    timer: Cell<Option<Instant>>,
    stopped: Cell<bool>,
    wake_rx: UnixStream,
    wake_tx: Arc<UnixStream>,
}

/// Run the callback in `slot` without holding the borrow, so it may call
/// back into the loop (or replace itself).
fn call(slot: &Slot) {
    let Some(mut f) = slot.borrow_mut().take() else {
        return;
    };
    f();
    slot.borrow_mut().get_or_insert(f);
}

#[derive(Clone)]
pub struct MainLoop {
    inner: Rc<Inner>,
}

impl MainLoop {
    pub fn new() -> std::io::Result<Self> {
        let (wake_rx, wake_tx) = UnixStream::pair()?;
        wake_rx.set_nonblocking(true)?;
        wake_tx.set_nonblocking(true)?;
        Ok(Self {
            inner: Rc::new(Inner {
                on_wake: RefCell::default(),
                on_timer: RefCell::default(),
                source: RefCell::default(),
                source_fd: RefCell::default(),
                source_due: Cell::new(None),
                queue: RefCell::default(),
                timer: Cell::new(None),
                stopped: Cell::new(false),
                wake_rx,
                wake_tx: Arc::new(wake_tx),
            }),
        })
    }

    /// Callable from any thread: runs `on_wake` on the loop's thread.
    /// Wake-ups coalesce (a full pipe already means "wake up").
    pub fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let tx = self.inner.wake_tx.clone();
        Arc::new(move || {
            let _ = (&*tx).write(&[1]);
        })
    }

    pub fn on_wake(&self, f: Box<dyn FnMut()>) {
        *self.inner.on_wake.borrow_mut() = Some(f);
    }

    pub fn on_timer(&self, f: Box<dyn FnMut()>) {
        *self.inner.on_timer.borrow_mut() = Some(f);
    }

    /// Fire `on_timer` once at `at`; `None` disarms. Re-arming replaces.
    pub fn set_timer(&self, at: Option<Instant>) {
        self.inner.timer.set(at);
    }

    /// Run `f` once on the next pass of the loop.
    pub fn perform(&self, f: Box<dyn FnOnce()>) {
        self.inner.queue.borrow_mut().push(f);
    }

    /// Make `run` return after the current pass.
    pub fn stop(&self) {
        self.inner.stopped.set(true);
    }

    /// The one event source (the X connection): `pump` runs when `fd` is
    /// readable and before every sleep.
    pub fn set_source(&self, fd: OwnedFd, pump: Box<dyn FnMut()>) {
        *self.inner.source_fd.borrow_mut() = Some(fd);
        *self.inner.source.borrow_mut() = Some(pump);
    }

    /// Wake the loop (and so the source's pump) no later than `at`.
    pub fn set_source_due(&self, at: Option<Instant>) {
        self.inner.source_due.set(at);
    }

    /// Blocks until `stop`.
    pub fn run(self) {
        let s = &self.inner;
        while !s.stopped.get() {
            let queued = std::mem::take(&mut *s.queue.borrow_mut());
            for f in queued {
                f();
            }
            call(&s.source);
            if s.stopped.get() {
                break;
            }
            if !s.queue.borrow().is_empty() {
                continue;
            }
            let now = Instant::now();
            if s.timer.get().is_some_and(|at| at <= now) {
                s.timer.set(None);
                call(&s.on_timer);
                continue;
            }
            if s.source_due.get().is_some_and(|at| at <= now) {
                s.source_due.set(None);
                continue;
            }
            let next = [s.timer.get(), s.source_due.get()]
                .into_iter()
                .flatten()
                .min();
            let timeout = match next {
                Some(at) => {
                    let left = at.saturating_duration_since(now);
                    Some(Timespec {
                        tv_sec: left.as_secs() as i64,
                        tv_nsec: left.subsec_nanos().into(),
                    })
                }
                None => None,
            };
            let woken = {
                let src = s.source_fd.borrow();
                let mut fds = vec![PollFd::new(&s.wake_rx, PollFlags::IN)];
                if let Some(fd) = src.as_ref() {
                    fds.push(PollFd::from_borrowed_fd(fd.as_fd(), PollFlags::IN));
                }
                match poll(&mut fds, timeout.as_ref()) {
                    Ok(_) => fds[0].revents().contains(PollFlags::IN),
                    Err(rustix::io::Errno::INTR) => false,
                    Err(e) => {
                        tracing::error!("poll: {e}");
                        return;
                    }
                }
            };
            if woken {
                let mut buf = [0u8; 64];
                while matches!((&s.wake_rx).read(&mut buf), Ok(n) if n == buf.len()) {}
                call(&s.on_wake);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn timer_wake_and_perform_all_run_on_the_loop() {
        let ml = MainLoop::new().unwrap();
        let log: Rc<RefCell<Vec<&str>>> = Rc::default();
        {
            let (l, m) = (log.clone(), ml.clone());
            ml.on_timer(Box::new(move || {
                l.borrow_mut().push("timer");
                m.stop();
            }));
        }
        {
            let (l, m) = (log.clone(), ml.clone());
            ml.on_wake(Box::new(move || {
                l.borrow_mut().push("wake");
                m.set_timer(Some(Instant::now() + Duration::from_millis(5)));
            }));
        }
        {
            let l = log.clone();
            ml.perform(Box::new(move || l.borrow_mut().push("perform")));
        }
        let wake = ml.waker();
        std::thread::spawn(move || wake());
        ml.run();
        assert_eq!(*log.borrow(), ["perform", "wake", "timer"]);
    }
}
