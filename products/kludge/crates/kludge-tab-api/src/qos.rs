//! Thread quality of service: background work off the frame path's cores.
//!
//! macOS schedules by QoS class. A thread nobody classed runs at the
//! default class, the same as the session loop that draws a key's frame,
//! so a busy pool of default-class threads (ONNX Runtime embedding a
//! project, the local model's CPU path) competes with every frame.
//! Work nobody waits on frame by frame runs at `UTILITY` instead, which
//! the scheduler puts behind default-class work and Apple Silicon steers
//! to the efficiency cores: with 20 such threads spinning, the scroll
//! probe's key-to-frame p95 stayed at 1.9 ms (55 ms with them at the
//! default class; `scroll_perf_tests`, kludge-core).
//!
//! Raising the frame path instead does nothing measurable: a CLI
//! process's `USER_INTERACTIVE` threads still run at base priority 31
//! (`ps -M`), so they get no edge over the default class - which is
//! why there is no `interactive()` here.
//!
//! A thread does not inherit its creator's class (pthreads start at the
//! default), so a pool's threads are classed one by one, in the pool's
//! start hook; a process spawned from a classed thread starts at its own
//! default whatever that class (both pinned by the tests below).
//! Elsewhere every call is a no-op; `KLUDGE_QOS=off` turns it off.

/// A thread's class, to put back later ([`restore`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Qos(u32);

#[cfg(target_os = "macos")]
mod sys {
    // <pthread/qos.h>; the values are `qos_class_t`'s.
    pub const DEFAULT: u32 = 0x15;
    pub const UTILITY: u32 = 0x11;
    unsafe extern "C" {
        pub fn pthread_set_qos_class_self_np(class: u32, relative_priority: i32) -> i32;
        pub fn qos_class_self() -> u32;
    }
}

/// Work nobody waits on frame by frame (indexing, embedding a project,
/// generating a draft): behind the frame path, efficiency cores first.
pub fn background_work() {
    #[cfg(target_os = "macos")]
    set(sys::UTILITY);
}

/// [`background_work`] for the rest of the scope, then the class the
/// thread had: for work run on a shared pool (`spawn_blocking`).
pub fn background_scope() -> Scope {
    let before = current();
    background_work();
    Scope(before)
}

/// This thread's class now.
pub fn current() -> Qos {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: reads the calling thread's own class; no arguments.
        Qos(unsafe { sys::qos_class_self() })
    }
    #[cfg(not(target_os = "macos"))]
    {
        Qos(0)
    }
}

/// Put back a class [`current`] read. An unspecified one goes back to
/// the default class.
pub fn restore(q: Qos) {
    #[cfg(target_os = "macos")]
    set(if q.0 == 0 { sys::DEFAULT } else { q.0 });
    #[cfg(not(target_os = "macos"))]
    let _ = q;
}

/// Restores the thread's class on drop ([`background_scope`]).
pub struct Scope(Qos);

impl Drop for Scope {
    fn drop(&mut self) {
        restore(self.0);
    }
}

/// Whether this process classes its background work: macOS, unless
/// `KLUDGE_QOS=off` (read once) - the A/B switch the scroll probes
/// measure with, and a way out should a class misbehave. `main` also
/// hands it to `kludge_lsp::set_background_qos` (language servers
/// spawned through `taskpolicy -c utility`).
pub fn enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var("KLUDGE_QOS").as_deref() != Ok("off"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[cfg(target_os = "macos")]
fn set(class: u32) {
    if !enabled() {
        return;
    }
    // SAFETY: sets the calling thread's own class; an unknown class is
    // refused with an error code, never undefined behaviour.
    let _ = unsafe { sys::pthread_set_qos_class_self_np(class, 0) };
}

/// Whether `q` is the background-work class (always true off macOS).
pub fn is_background(q: Qos) -> bool {
    #[cfg(target_os = "macos")]
    {
        q.0 == sys::UTILITY
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = q;
        true
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_class_is_set_and_restored_per_thread_and_not_inherited() {
        std::thread::spawn(|| {
            let start = current();
            {
                let _g = background_scope();
                assert!(is_background(current()));
                let child = std::thread::spawn(current).join().unwrap();
                assert!(!is_background(child), "{child:?}");
            }
            assert_eq!(current(), start);
            background_work();
            assert!(is_background(current()));
        })
        .join()
        .unwrap();
    }

    /// A process's main thread starts at its own default whatever the
    /// class of the thread that spawned it: a `git` or a shell started
    /// from a background thread is not slowed down.
    #[test]
    fn a_child_process_starts_the_same_from_any_class() {
        // The child's main thread reads its own class (python3's ctypes).
        let read = || {
            std::process::Command::new("python3")
                .args([
                    "-c",
                    "import ctypes; print(ctypes.CDLL(None).qos_class_self())",
                ])
                .output()
                .ok()
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .trim()
                        .parse::<u32>()
                        .ok()
                })
        };
        let classes = std::thread::spawn(move || {
            let from_background = {
                let _g = background_scope();
                read()
            };
            (from_background, read())
        })
        .join()
        .unwrap();
        let (Some(a), Some(b)) = classes else {
            println!("skipped: no python3");
            return;
        };
        assert_eq!(a, b, "{a:#x} vs {b:#x}");
    }
}
