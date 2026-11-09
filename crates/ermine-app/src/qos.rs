//! Chromium's background threads at quit (macOS).
//!
//! Chromium runs its chores (database opens, preference, cookie and cache writes) on
//! thread-pool workers of QoS class background or utility. macOS gives such threads only
//! what the CPU has left over, and on Apple silicon background threads run on the
//! efficiency cores alone: while other work keeps every core busy (a build), they make no
//! progress for as long as that lasts. Chromium's shutdown waits for them: the thread pool
//! for every task that is already running or must not be skipped, the browser for the
//! network service process (up to 10 s), whose own thread pool waits for its background
//! workers. Chromium's teardown watchdog (`chrome/browser/shutdown_watchdog_mac.cc`) ends
//! the browser with status 2 ("Teardown watchdog expired") 10 s into that, and the network
//! service is left behind with its writes. Chromium does raise a worker to default QoS when
//! it starts its next task during shutdown, but a thread in the middle of a task, or one
//! created at background QoS that has not run yet, never gets there.
//!
//! [`quitting`] (browser process) applies a QoS override
//! (`pthread_override_qos_class_start_np`, the API for such priority inversions) to every
//! thread of the process and asks each helper process to do the same with `SIGUSR2`;
//! [`boost_on_signal`] (helper processes, before CEF starts) is the helper's side, a
//! dispatch source that costs nothing until the signal comes, which also lifts the App Nap
//! stand-in Chromium puts on the renderers of hidden pages. Threads and helpers created
//! after that are boosted and signalled every 10 ms until the process exits. Nothing is
//! undone: the process is on its way out.
//!
//! A helper whose browser is gone without that (the watchdog's `_exit`, a crash, a kill)
//! does the same by itself: [`boost_on_signal`] also watches the parent process
//! (`DISPATCH_PROC_EXIT`), boosts when it exits, and ends the helper [`ORPHAN_GRACE`]
//! later if it is still there. Before, the network service stranded by the watchdog kept
//! running with launchd as its parent, as long as its starved writes took, and an upgrade
//! (`install.sh`) could start the next browser on the same profile next to it.

#[cfg(target_os = "macos")]
mod imp {
    use std::collections::HashSet;
    use std::ffi::{OsString, c_void};
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::sync::Once;
    use std::time::Duration;

    /// `QOS_CLASS_USER_INITIATED` (`sys/qos.h`).
    const QOS_CLASS_USER_INITIATED: u32 = 0x19;
    /// Asks a helper to boost itself; helpers ignore it otherwise (`boost_on_signal`).
    const SIGNAL: libc::c_int = libc::SIGUSR2;
    /// `DISPATCH_PROC_EXIT` (`dispatch/source.h`).
    const DISPATCH_PROC_EXIT: usize = 0x8000_0000;
    /// How long a helper whose browser is gone may go on finishing its work, boosted.
    pub const ORPHAN_GRACE: Duration = Duration::from_secs(10);

    #[repr(C)]
    struct SourceType {
        _private: [u8; 0],
    }

    unsafe extern "C" {
        static mach_task_self_: libc::mach_port_t;
        /// `pthread/qos.h`, macOS 10.10+; returns an override handle we never end.
        fn pthread_override_qos_class_start_np(
            thread: libc::pthread_t,
            qos_class: u32,
            relative_priority: libc::c_int,
        ) -> *mut c_void;
        fn mach_port_deallocate(
            task: libc::mach_port_t,
            name: libc::mach_port_t,
        ) -> libc::kern_return_t;
        fn task_policy_set(
            task: libc::mach_port_t,
            flavor: u32,
            policy: *mut libc::c_int,
            count: u32,
        ) -> libc::kern_return_t;
        // libdispatch, part of libSystem.
        static _dispatch_source_type_signal: SourceType;
        static _dispatch_source_type_proc: SourceType;
        fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut c_void;
        fn dispatch_source_create(
            ty: *const SourceType,
            handle: usize,
            mask: usize,
            queue: *mut c_void,
        ) -> *mut c_void;
        fn dispatch_source_set_event_handler_f(
            source: *mut c_void,
            handler: extern "C" fn(*mut c_void),
        );
        fn dispatch_resume(object: *mut c_void);
    }

    /// Override the QoS of every thread of this process not in `done`; adds them to it.
    fn boost_threads(done: &mut HashSet<libc::pthread_t>) {
        // SAFETY: task_threads hands back send rights and an array that we own; every
        // right is released and the array deallocated with the size it was given.
        unsafe {
            let task = mach_task_self_;
            let mut list: libc::thread_act_array_t = std::ptr::null_mut();
            let mut count: libc::mach_msg_type_number_t = 0;
            if libc::task_threads(task, &mut list, &mut count) != libc::KERN_SUCCESS {
                return;
            }
            for i in 0..count as usize {
                let port = *list.add(i);
                let thread = libc::pthread_from_mach_thread_np(port);
                if thread != 0 && done.insert(thread) {
                    pthread_override_qos_class_start_np(thread, QOS_CLASS_USER_INITIATED, 0);
                }
                mach_port_deallocate(task, port);
            }
            libc::vm_deallocate(
                task,
                list as libc::vm_address_t,
                count as usize * std::mem::size_of::<libc::thread_act_t>(),
            );
        }
    }

    /// Send `SIGUSR2` to the helpers not in `done`; adds them to it.
    fn signal_helpers(done: &mut HashSet<libc::pid_t>) {
        for pid in helpers() {
            if done.insert(pid) {
                // SAFETY: plain kill(2) on a child of ours.
                unsafe { libc::kill(pid, SIGNAL) };
            }
        }
    }

    /// Boost every thread now and, from a thread of our own, the ones created later; in
    /// the browser (`helpers`) the same for helper processes, which Chromium may start
    /// during shutdown too.
    fn boost(helpers: bool) {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let mut threads = HashSet::new();
            let mut pids = HashSet::new();
            let tick = move |threads: &mut _, pids: &mut _| {
                if helpers {
                    signal_helpers(pids);
                }
                boost_threads(threads);
            };
            tick(&mut threads, &mut pids);
            let spawned = std::thread::Builder::new()
                .name("qos-boost".into())
                .spawn(move || {
                    loop {
                        std::thread::sleep(Duration::from_millis(10));
                        tick(&mut threads, &mut pids);
                    }
                });
            drop(spawned);
        });
    }

    /// This process's children with their executables.
    fn children() -> Vec<(libc::pid_t, PathBuf)> {
        let mut pids: Vec<libc::pid_t> = vec![0; 512];
        // SAFETY: the buffer and its size in bytes match; the result is a count of pids.
        let n = unsafe {
            libc::proc_listchildpids(
                libc::getpid(),
                pids.as_mut_ptr().cast(),
                std::mem::size_of_val(pids.as_slice()) as libc::c_int,
            )
        };
        pids.truncate(n.clamp(0, pids.len() as libc::c_int) as usize);
        pids.into_iter()
            .filter_map(|pid| {
                let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
                // SAFETY: the buffer and its size match.
                let len =
                    unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
                buf.truncate(usize::try_from(len).ok().filter(|&l| l > 0)?);
                Some((pid, PathBuf::from(OsString::from_vec(buf))))
            })
            .collect()
    }

    /// Our helper processes among the children: executables named `ermine Helper…` in
    /// the bundle's Frameworks directory, never a plugin or a command Ermine started,
    /// which `SIGUSR2` would end.
    fn helpers() -> Vec<libc::pid_t> {
        let Some(frameworks) = std::env::current_exe()
            .ok()
            .and_then(|e| Some(e.parent()?.parent()?.join("Frameworks")))
        else {
            return Vec::new();
        };
        children()
            .into_iter()
            .filter(|(_, path)| {
                path.starts_with(&frameworks)
                    && path
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with("ermine Helper"))
            })
            .map(|(pid, _)| pid)
            .collect()
    }

    pub fn quitting() {
        boost(true);
    }

    /// Undo what Chromium does to the helper of a hidden page (`base::Process::SetPriority`
    /// with `kBestEffort`): the background-application role and the suppression policy that
    /// stands in for App Nap. Under them no thread override helps, and such a renderer
    /// could take seconds to exit after the browser had gone.
    fn unsuppress() {
        const TASK_CATEGORY_POLICY: u32 = 1;
        const TASK_FOREGROUND_APPLICATION: libc::c_int = 1;
        /// `task_policy.h`; the struct (16 integers, all 0 = inactive) is in
        /// `task_policy_private.h`, as Chromium's `process_mac.cc` copies it.
        const TASK_SUPPRESSION_POLICY: u32 = 3;
        let mut role = [TASK_FOREGROUND_APPLICATION];
        let mut suppression = [0 as libc::c_int; 16];
        // SAFETY: each buffer holds the number of integers passed with it.
        unsafe {
            task_policy_set(mach_task_self_, TASK_CATEGORY_POLICY, role.as_mut_ptr(), 1);
            task_policy_set(
                mach_task_self_,
                TASK_SUPPRESSION_POLICY,
                suppression.as_mut_ptr(),
                suppression.len() as u32,
            );
        }
    }

    extern "C" fn signalled(_: *mut c_void) {
        unsuppress();
        boost(false);
    }

    /// The browser (our parent) exited: boost as at a quit, and end this process
    /// `ORPHAN_GRACE` later unless it ended itself.
    extern "C" fn orphaned(_: *mut c_void) {
        signalled(std::ptr::null_mut());
        let _ = std::thread::Builder::new()
            .name("orphan-exit".into())
            .spawn(|| {
                std::thread::sleep(ORPHAN_GRACE);
                // SAFETY: _exit(2) ends the process without running anything else; what
                // the helper had not written by now is what a crash would lose.
                unsafe { libc::_exit(0) };
            });
    }

    pub fn boost_on_signal() {
        // SAFETY: SIG_IGN keeps the signal from ending the process (Chromium resets only
        // the signals it handles); the dispatch sources still see it and the parent's
        // exit, on a queue of user-initiated QoS so that the boost itself is not starved.
        // The sources are registered before the sandbox starts and live as long as the
        // process.
        unsafe {
            libc::signal(SIGNAL, libc::SIG_IGN);
            let queue = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED as isize, 0);
            let source =
                dispatch_source_create(&_dispatch_source_type_signal, SIGNAL as usize, 0, queue);
            if !source.is_null() {
                dispatch_source_set_event_handler_f(source, signalled);
                dispatch_resume(source);
            }
            // A helper started by anything but a browser (launchd as the parent) has no
            // browser to outlive.
            let parent = libc::getppid();
            if parent <= 1 {
                return;
            }
            let source = dispatch_source_create(
                &_dispatch_source_type_proc,
                parent as usize,
                DISPATCH_PROC_EXIT,
                queue,
            );
            if !source.is_null() {
                dispatch_source_set_event_handler_f(source, orphaned);
                dispatch_resume(source);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn boosts_every_thread_once() {
            let mut done = HashSet::new();
            boost_threads(&mut done);
            assert!(done.contains(&unsafe { libc::pthread_self() }));
            let n = done.len();
            boost_threads(&mut done);
            assert!(done.len() >= n);
        }

        /// The child side of `orphan_ends_after_grace`: a helper's watch, then a long sleep.
        #[test]
        fn orphan_child() {
            if std::env::var_os("ERMINE_QOS_ORPHAN_CHILD").is_none() {
                return;
            }
            boost_on_signal();
            std::thread::sleep(Duration::from_secs(60));
        }

        /// A helper whose parent exits ends `ORPHAN_GRACE` later, not when its work is done.
        #[test]
        fn orphan_ends_after_grace() {
            let exe = std::env::current_exe().unwrap();
            // The parent: starts the child, stays a second (the child watches it), exits.
            let out = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg("\"$0\" --exact qos::imp::tests::orphan_child --nocapture >/dev/null 2>&1 & echo $!; sleep 1")
                .arg(&exe)
                .env("ERMINE_QOS_ORPHAN_CHILD", "1")
                .output()
                .unwrap();
            let pid: libc::pid_t = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
            let gone_after = |limit: Duration| {
                let start = std::time::Instant::now();
                // SAFETY: kill(2) with signal 0 only asks whether the pid exists.
                while unsafe { libc::kill(pid, 0) } == 0 {
                    if start.elapsed() > limit {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Some(start.elapsed())
            };
            assert_eq!(gone_after(ORPHAN_GRACE - Duration::from_secs(2)), None);
            let t = gone_after(Duration::from_secs(10));
            // SAFETY: our own child's pid, in case it outlived the limit.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            assert!(t.is_some(), "the orphan outlived ORPHAN_GRACE by 10 s");
        }

        #[test]
        fn lists_children_with_their_executables() {
            let mut child = std::process::Command::new("/bin/sleep")
                .arg("5")
                .spawn()
                .unwrap();
            let pid = child.id() as libc::pid_t;
            let found = children().into_iter().find(|(p, _)| *p == pid);
            child.kill().ok();
            child.wait().ok();
            assert_eq!(
                found.map(|(_, path)| path),
                Some(PathBuf::from("/bin/sleep"))
            );
            // A test binary is no bundle: nothing to signal.
            assert!(helpers().is_empty());
        }
    }
}

/// The browser is quitting: run the rest of its life, and its helpers', at user-initiated
/// QoS or above, so that Chromium's shutdown does not wait on starved background threads.
/// Idempotent; no-op off macOS.
#[allow(dead_code)] // used by the browser binary only
pub fn quitting() {
    #[cfg(target_os = "macos")]
    imp::quitting();
}

/// Helper process: boost this process's threads when the browser quits (`quitting`), and
/// when it is gone without quitting, also end this process `ORPHAN_GRACE` later.
/// Call before CEF starts. No-op off macOS.
#[allow(dead_code)] // used by the helper binary only
pub fn boost_on_signal() {
    #[cfg(target_os = "macos")]
    imp::boost_on_signal();
}
