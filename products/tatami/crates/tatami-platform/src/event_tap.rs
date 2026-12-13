//! The global key tap: a session `CGEventTap` that turns key events into
//! `RawKeyEvent`s and lets the sink swallow them.
//!
//! An active tap holds every keystroke on the Mac until its callback
//! returns, so the callback must never wait on anything that can be slow.
//! The main thread can be: one AX call to a hung app blocks it for up to
//! the messaging timeout, and a frame write is several calls. So the tap
//! has a thread and a run loop of its own. Its callback hands the key to
//! the main thread and waits at most `KEY_BUDGET` for the answer; with no
//! answer in time the key goes to the app untouched, and so does every
//! key after it, without waiting, until the main thread is back. A busy
//! tatami costs a missed binding, never the keyboard.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, CFRunLoopSourceContext,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use tatami_core::{KeyDisposition, KeySink, Mods, PlatformError, RawKeyEvent};

use crate::ax;
use crate::runloop::{Signal, common_modes, main_run_loop};

/// The longest one key may be held waiting for the main thread. Far under
/// what a person notices and under macOS's own tap timeout; a healthy
/// main thread answers in well under a millisecond.
const KEY_BUDGET: Duration = Duration::from_millis(50);

/// How long `Drop` waits for the tap thread to leave its run loop.
const STOP_WAIT: Duration = Duration::from_secs(1);

/// Device-independent modifier bits; Fn, CapsLock and the numeric-pad bit are ignored.
pub fn mods_from_flags(flags: u64) -> Mods {
    let has = |m: CGEventFlags| flags & m.bits() != 0;
    Mods {
        alt: has(CGEventFlags::MaskAlternate),
        shift: has(CGEventFlags::MaskShift),
        ctrl: has(CGEventFlags::MaskControl),
        cmd: has(CGEventFlags::MaskCommand),
    }
}

/// What the two sides of the hand-off share.
#[derive(Default)]
struct Flags {
    /// Keys up to this number went to the app unanswered; the main thread
    /// must not act on them when it finally sees them.
    abandoned: AtomicU64,
    /// The main thread missed a deadline and has not been back since:
    /// keys pass without waiting.
    stalled: AtomicBool,
    /// Keys passed unanswered since the stall began, for the log.
    passed: AtomicU64,
}

/// The tap thread's side: asks the main thread about a key, for a bounded time.
struct Asker {
    tx: Sender<(u64, RawKeyEvent)>,
    rx: Receiver<(u64, KeyDisposition)>,
    seq: u64,
    flags: Arc<Flags>,
    wake: Box<dyn Fn() + Send>,
}

/// The main thread's side: answers the keys that are still waiting.
struct Server {
    rx: Receiver<(u64, RawKeyEvent)>,
    tx: Sender<(u64, KeyDisposition)>,
    flags: Arc<Flags>,
    sink: KeySink,
}

fn handoff(sink: KeySink, wake: Box<dyn Fn() + Send>) -> (Asker, Server) {
    let (ask_tx, ask_rx) = channel();
    let (answer_tx, answer_rx) = channel();
    let flags = Arc::new(Flags::default());
    (
        Asker {
            tx: ask_tx,
            rx: answer_rx,
            seq: 0,
            flags: flags.clone(),
            wake,
        },
        Server {
            rx: ask_rx,
            tx: answer_tx,
            flags,
            sink,
        },
    )
}

impl Asker {
    /// Never takes longer than `budget`, whatever the main thread is doing.
    fn ask(&mut self, ev: RawKeyEvent, budget: Duration) -> KeyDisposition {
        if self.flags.stalled.load(Ordering::Acquire) {
            // Still wake it: its next pass is what ends the stall.
            self.flags.passed.fetch_add(1, Ordering::Relaxed);
            (self.wake)();
            return KeyDisposition::Pass;
        }
        self.seq += 1;
        let seq = self.seq;
        if self.tx.send((seq, ev)).is_err() {
            return KeyDisposition::Pass;
        }
        (self.wake)();
        let deadline = Instant::now() + budget;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok((s, d)) if s == seq => return d,
                // A late answer to a key that has already gone through.
                Ok(_) => {}
                Err(_) => {
                    self.flags.abandoned.store(seq, Ordering::Release);
                    self.flags.stalled.store(true, Ordering::Release);
                    self.flags.passed.fetch_add(1, Ordering::Relaxed);
                    return KeyDisposition::Pass;
                }
            }
        }
    }
}

impl Server {
    fn serve(&mut self) {
        while let Ok((seq, ev)) = self.rx.try_recv() {
            // The app already has this key; acting on it now would do the
            // binding a second time, late.
            if seq <= self.flags.abandoned.load(Ordering::Acquire) {
                continue;
            }
            let d = (self.sink)(ev);
            let _ = self.tx.send((seq, d));
        }
        if self.flags.stalled.swap(false, Ordering::AcqRel) {
            let keys = self.flags.passed.swap(0, Ordering::Relaxed);
            tracing::warn!(
                keys,
                "main thread was busy for over {} ms; keys went to the apps untouched meanwhile",
                KEY_BUDGET.as_millis()
            );
        }
    }
}

/// What the tap callback reaches through its `user_info` pointer. Lives on
/// the tap thread.
struct TapState {
    asker: Asker,
    port: Option<CFRetained<CFMachPort>>,
}

/// The tap thread's run loop, to stop it from the main thread.
struct TapLoop(CFRetained<CFRunLoop>);
// SAFETY: only `CFRunLoopStop` is called through it, which is thread-safe.
unsafe impl Send for TapLoop {}

/// Owns the tap; dropping it stops the tap thread and removes the tap.
pub struct KeyTap {
    tap_loop: TapLoop,
    thread: Option<JoinHandle<()>>,
    serve_src: CFRetained<CFRunLoopSource>,
    server: NonNull<Option<Server>>,
}

unsafe extern "C" {
    fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
}
const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;

impl KeyTap {
    /// Main thread only: `sink` is called there, never on the tap thread.
    pub fn install(sink: KeySink) -> Result<KeyTap, PlatformError> {
        if !ax::is_trusted() {
            return Err(PlatformError::NotTrusted);
        }
        let main = main_run_loop();
        let server = NonNull::from(Box::leak(Box::new(None::<Server>)));
        let mut ctx = CFRunLoopSourceContext {
            version: 0,
            info: server.as_ptr().cast(),
            retain: None,
            release: None,
            copyDescription: None,
            equal: None,
            hash: None,
            schedule: None,
            cancel: None,
            perform: Some(serve_perform),
        };
        // SAFETY: `ctx` is a valid version-0 context; CF copies it. `server`
        // stays valid until `Drop`, which invalidates the source first.
        let serve_src =
            unsafe { CFRunLoopSource::new(None, 0, &mut ctx) }.expect("CFRunLoopSource");
        let signal = Signal::new(serve_src.clone(), main.clone());
        let (asker, srv) = handoff(sink, Box::new(move || signal.fire()));
        // SAFETY: the source is not on a run loop yet, so this is the only access.
        unsafe { *server.as_ptr() = Some(srv) };
        main.add_source(Some(&serve_src), common_modes());

        let (ready_tx, ready_rx) = channel::<Result<TapLoop, &'static str>>();
        let spawned = thread::Builder::new()
            .name("key-tap".into())
            .spawn(move || tap_thread(asker, ready_tx));
        let started = match spawned {
            Ok(thread) => match ready_rx.recv() {
                Ok(Ok(tap_loop)) => Ok((thread, tap_loop)),
                Ok(Err(why)) => Err(why),
                Err(_) => Err("the key tap thread died"),
            },
            Err(_) => Err("the key tap thread could not start"),
        };
        match started {
            Ok((thread, tap_loop)) => Ok(KeyTap {
                tap_loop,
                thread: Some(thread),
                serve_src,
                server,
            }),
            Err(why) => {
                free_server(&serve_src, server);
                Err(PlatformError::Other(why.into()))
            }
        }
    }
}

/// Take the serving source off the main run loop and free what it points at.
fn free_server(src: &CFRunLoopSource, server: NonNull<Option<Server>>) {
    main_run_loop().remove_source(Some(src), common_modes());
    src.invalidate();
    // SAFETY: the source is invalidated, so `serve_perform` cannot run again,
    // and we are on the main thread, so it is not running now.
    drop(unsafe { Box::from_raw(server.as_ptr()) });
}

impl Drop for KeyTap {
    fn drop(&mut self) {
        // The thread may not have entered its run loop yet, where a stop
        // would be lost: ask until it has gone, but never wait for ever.
        let deadline = Instant::now() + STOP_WAIT;
        if let Some(thread) = self.thread.take() {
            loop {
                self.tap_loop.0.stop();
                if thread.is_finished() {
                    let _ = thread.join();
                    break;
                }
                if Instant::now() >= deadline {
                    tracing::warn!("key tap thread did not stop; leaving it");
                    break;
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
        free_server(&self.serve_src, self.server);
    }
}

/// Main thread: answer the keys the tap thread is waiting on.
unsafe extern "C-unwind" fn serve_perform(info: *mut c_void) {
    // SAFETY: `info` is the `Option<Server>` from `install`, freed only after
    // the source is invalidated; main thread only, and it does not re-enter.
    if let Some(server) = unsafe { &mut *info.cast::<Option<Server>>() } {
        server.serve();
    }
}

/// The tap thread: create the tap, run its loop until `Drop` stops it.
fn tap_thread(asker: Asker, ready: Sender<Result<TapLoop, &'static str>>) {
    // Keys are the most interactive work there is; a default-priority
    // thread can be starved on a loaded machine.
    // SAFETY: plain value arguments, acts on the calling thread only.
    unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) };
    let state = Box::into_raw(Box::new(TapState { asker, port: None }));
    let mask = [
        CGEventType::KeyDown,
        CGEventType::KeyUp,
        CGEventType::FlagsChanged,
    ]
    .iter()
    .fold(0u64, |m, t| m | 1 << t.0);
    // SAFETY: `tap_callback` matches the callback ABI; `state` stays valid
    // until the end of this function, which removes the tap first.
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            mask,
            Some(tap_callback),
            state.cast(),
        )
    };
    let src = port
        .as_ref()
        .and_then(|p| CFMachPort::new_run_loop_source(None, Some(p), 0));
    let run_loop = CFRunLoop::current();
    let (Some(port), Some(src), Some(run_loop)) = (port, src, run_loop) else {
        // SAFETY: the tap never reached a run loop, so the callback never saw `state`.
        drop(unsafe { Box::from_raw(state) });
        let _ = ready.send(Err("CGEventTapCreate failed"));
        return;
    };
    // SAFETY: the callback cannot run yet (not on a run loop), so this is the only access.
    unsafe { (*state).port = Some(port.clone()) };
    run_loop.add_source(Some(&src), common_modes());
    CGEvent::tap_enable(&port, true);
    if ready.send(Ok(TapLoop(run_loop.clone()))).is_ok() {
        CFRunLoop::run();
    }
    CGEvent::tap_enable(&port, false);
    run_loop.remove_source(Some(&src), common_modes());
    port.invalidate();
    // SAFETY: the tap is off the run loop and invalidated; no callback can see `state` now.
    drop(unsafe { Box::from_raw(state) });
}

unsafe extern "C-unwind" fn tap_callback(
    _: CGEventTapProxy,
    ty: CGEventType,
    event: NonNull<CGEvent>,
    info: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: `info` is the `TapState` from `tap_thread`, freed only after the tap is
    // removed; the callback runs on that thread only and does not re-enter.
    let st = unsafe { &mut *info.cast::<TapState>() };
    // SAFETY: CG passes a live event for the duration of the callback.
    let ev = Some(unsafe { event.as_ref() });
    let mods = || mods_from_flags(CGEvent::flags(ev).bits());
    let keycode = || CGEvent::integer_value_field(ev, CGEventField::KeyboardEventKeycode) as u16;
    let key = match ty {
        CGEventType::KeyDown => RawKeyEvent::Down {
            keycode: keycode(),
            mods: mods(),
            repeat: CGEvent::integer_value_field(ev, CGEventField::KeyboardEventAutorepeat) != 0,
        },
        CGEventType::KeyUp => RawKeyEvent::Up {
            keycode: keycode(),
            mods: mods(),
        },
        CGEventType::FlagsChanged => RawKeyEvent::Flags { mods: mods() },
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput => {
            tracing::warn!(?ty, "event tap disabled by macOS; re-enabling");
            if let Some(p) = &st.port {
                CGEvent::tap_enable(p, true);
            }
            return event.as_ptr();
        }
        _ => return event.as_ptr(),
    };
    match st.asker.ask(key, KEY_BUDGET) {
        KeyDisposition::Swallow => ptr::null_mut(),
        KeyDisposition::Pass => event.as_ptr(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods_ignore_fn_capslock_numpad() {
        let f = |m: CGEventFlags| m.bits();
        let all = f(CGEventFlags::MaskAlternate)
            | f(CGEventFlags::MaskShift)
            | f(CGEventFlags::MaskControl)
            | f(CGEventFlags::MaskCommand);
        let noise = f(CGEventFlags::MaskSecondaryFn)
            | f(CGEventFlags::MaskAlphaShift)
            | f(CGEventFlags::MaskNumericPad)
            | 0x100; // device-dependent left-control bit
        assert_eq!(mods_from_flags(noise), Mods::default());
        assert_eq!(
            mods_from_flags(all | noise),
            Mods {
                alt: true,
                shift: true,
                ctrl: true,
                cmd: true
            }
        );
        let alt_shift =
            mods_from_flags(f(CGEventFlags::MaskAlternate) | f(CGEventFlags::MaskShift));
        assert!(alt_shift.alt && alt_shift.shift && !alt_shift.ctrl && !alt_shift.cmd);
    }

    const K: RawKeyEvent = RawKeyEvent::Flags {
        mods: Mods {
            alt: true,
            shift: false,
            ctrl: false,
            cmd: false,
        },
    };

    /// A hand-off whose sink swallows everything and counts what it saw.
    fn counted() -> (Asker, Server, Arc<AtomicU64>, Arc<AtomicU64>) {
        let (seen, wakes) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let (s, w) = (seen.clone(), wakes.clone());
        let (asker, server) = handoff(
            Box::new(move |_| {
                s.fetch_add(1, Ordering::Relaxed);
                KeyDisposition::Swallow
            }),
            Box::new(move || {
                w.fetch_add(1, Ordering::Relaxed);
            }),
        );
        (asker, server, seen, wakes)
    }

    #[test]
    fn a_live_main_thread_decides_the_key() {
        let (mut asker, mut server, seen, _) = counted();
        let tap = thread::spawn(move || asker.ask(K, Duration::from_secs(5)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while seen.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
            server.serve();
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(tap.join().unwrap(), KeyDisposition::Swallow);
    }

    #[test]
    fn a_busy_main_thread_never_holds_a_key() {
        let (mut asker, mut server, seen, wakes) = counted();
        let budget = Duration::from_millis(20);

        // Nobody serves: the first key waits its budget and passes.
        let t = Instant::now();
        assert_eq!(asker.ask(K, budget), KeyDisposition::Pass);
        assert!(t.elapsed() >= budget);
        assert!(t.elapsed() < Duration::from_secs(2));

        // The keys after it do not wait at all, and still wake the main thread.
        let t = Instant::now();
        for _ in 0..1000 {
            assert_eq!(asker.ask(K, Duration::from_secs(60)), KeyDisposition::Pass);
        }
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_eq!(wakes.load(Ordering::Relaxed), 1001);

        // Back again: the key that already reached the app is not acted on,
        // and the next one is asked about as usual.
        server.serve();
        assert_eq!(seen.load(Ordering::Relaxed), 0);
        let tap = thread::spawn(move || asker.ask(K, Duration::from_secs(5)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while seen.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
            server.serve();
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(tap.join().unwrap(), KeyDisposition::Swallow);
        assert_eq!(seen.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_main_thread_stuck_in_a_hung_call_never_holds_the_keyboard() {
        // The main thread in one AX call to a hung app (up to the
        // messaging timeout, and a frame write is several calls) while
        // keys arrive: each key is answered within the budget, the first
        // after waiting it out, the rest at once, and none is acted on
        // late when the main thread comes back.
        let (mut asker, mut server, seen, _) = counted();
        let budget = Duration::from_millis(50);
        // The tap thread types for a second and a half.
        let tap = thread::spawn(move || {
            let mut slowest = Duration::ZERO;
            let t = Instant::now();
            let mut keys = 0;
            while t.elapsed() < Duration::from_millis(1500) {
                let k = Instant::now();
                assert_eq!(asker.ask(K, budget), KeyDisposition::Pass);
                slowest = slowest.max(k.elapsed());
                keys += 1;
                thread::sleep(Duration::from_millis(10));
            }
            (keys, slowest)
        });
        // This thread is the main one, in the hung call: it serves
        // nothing for two seconds.
        thread::sleep(Duration::from_secs(2));
        let (keys, slowest) = tap.join().unwrap();
        server.serve();
        assert!(keys > 50, "keys kept flowing: {keys}");
        assert!(
            slowest < Duration::from_millis(250),
            "no key waited past its budget: {slowest:?}"
        );
        assert_eq!(seen.load(Ordering::Relaxed), 0, "nothing acted on late");
    }

    #[test]
    fn a_late_answer_is_not_taken_for_the_next_key() {
        let s = Arc::new(AtomicU64::new(0));
        let s2 = s.clone();
        let (mut asker, mut server) = handoff(
            // Swallow the first key it sees, pass the rest.
            Box::new(move |_| match s2.fetch_add(1, Ordering::Relaxed) {
                0 => KeyDisposition::Swallow,
                _ => KeyDisposition::Pass,
            }),
            Box::new(|| {}),
        );
        // The main thread takes key 1 off the queue just before the tap
        // gives up on it, so its answer arrives late.
        asker.seq = 1;
        asker.tx.send((1, K)).unwrap();
        server.serve();
        // Key 2 must get its own answer (Pass), not key 1's (Swallow).
        let tap = thread::spawn(move || asker.ask(K, Duration::from_secs(5)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while s.load(Ordering::Relaxed) < 2 && Instant::now() < deadline {
            server.serve();
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(tap.join().unwrap(), KeyDisposition::Pass);
    }

    #[test]
    fn a_gone_main_side_passes_keys() {
        let (mut asker, server, _, _) = counted();
        drop(server);
        let t = Instant::now();
        assert_eq!(asker.ask(K, Duration::from_secs(60)), KeyDisposition::Pass);
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}
