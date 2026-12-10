//! macOS glue: an `NSApplication` subclass that satisfies CEF's `CefAppProtocol`.
//!
//! CEF (Chromium) requires `NSApp` to implement `isHandlingSendEvent` / `setHandlingSendEvent:`
//! so it can detect nested event loops. winit 0.30 no longer subclasses `NSApplication`; it
//! swizzles `sendEvent:` on whatever class the shared application has. So we create our own
//! subclass *before* winit touches `NSApp`, and both cooperate: winit's swizzled `sendEvent:`
//! calls our original implementation, which maintains the CEF flag and calls `super`.
//!
//! It also takes the Apple Events a default browser gets: `GURL` (a link clicked in another
//! app) and `odoc` (an HTML file opened from Finder). winit's app delegate implements
//! neither `application:openURLs:` nor `application:openFiles:`, so the handlers are
//! installed on `NSApplicationWillFinishLaunchingNotification`: after AppKit's defaults,
//! before it dispatches the launch event (a link that starts Ermine). A hidden start
//! (`ermine --hidden`) also takes `rapp`, the reopen event, which shows it, and
//! [`become_regular`] turns it from an accessory app into a regular one then.

use cef::application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, class, define_class, extern_methods, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool, NSObjectProtocol},
    sel,
};
use objc2_app_kit::{
    NSApp, NSApplication, NSApplicationActivationPolicy,
    NSApplicationWillFinishLaunchingNotification, NSEvent,
};
use objc2_foundation::{NSString, NSURL};
use std::cell::Cell;

#[derive(Default)]
pub struct ErmineApplicationIvars {
    handling_send_event: Cell<Bool>,
}

define_class!(
    #[unsafe(super(NSApplication))]
    #[ivars = ErmineApplicationIvars]
    pub struct ErmineApplication;

    impl ErmineApplication {
        #[unsafe(method(sendEvent:))]
        unsafe fn send_event(&self, event: &NSEvent) {
            let was_sending = self.is_handling_send_event();
            if !was_sending {
                self.set_handling_send_event(true);
            }
            let _: () = unsafe { msg_send![super(self), sendEvent: event] };
            if !was_sending {
                self.set_handling_send_event(false);
            }
        }

        #[unsafe(method(ermineWillFinishLaunching:))]
        unsafe fn will_finish_launching(&self, _note: &AnyObject) {
            install_open_handlers(self);
        }

        #[unsafe(method(ermineOpenURL:withReplyEvent:))]
        unsafe fn open_url(&self, event: &AnyObject, _reply: &AnyObject) {
            let urls = unsafe { event_urls(event) };
            tracing::info!(?urls, "open event");
            if !urls.is_empty() {
                crate::shell::open_external(urls);
            }
        }

        /// `aevt`/`rapp`: Ermine opened again (Dock, Finder, `open -a`) while it runs.
        /// Installed only for a hidden start (`ermine --hidden`), which it shows; a
        /// normal start keeps AppKit's own handling.
        #[unsafe(method(ermineReopen:withReplyEvent:))]
        unsafe fn reopen(&self, _event: &AnyObject, _reply: &AnyObject) {
            tracing::info!("reopen event");
            crate::shell::reopened();
        }

        /// The Mac woke from sleep, its screens woke, or the session became active or was
        /// unlocked: pump Chromium at once (`shell/watch.rs`) rather than wait for it to
        /// ask, which after a long sleep it may not.
        #[unsafe(method(ermineWoke:))]
        unsafe fn woke(&self, note: &AnyObject) {
            let name: Option<Retained<NSString>> = unsafe { msg_send![note, name] };
            let why = match name.map(|n| n.to_string()).as_deref() {
                Some("NSWorkspaceDidWakeNotification") => "the Mac woke from sleep",
                Some("NSWorkspaceScreensDidWakeNotification") => "the screens woke",
                Some("NSWorkspaceSessionDidBecomeActiveNotification") => "the session became active",
                Some("com.apple.screenIsUnlocked") => "the screen was unlocked",
                _ => "the system woke",
            };
            crate::send(crate::UserEvent::SystemWoke(why));
        }

        /// Cocoa's default `terminate:` calls `exit()` without unwinding the run loop, which
        /// Chromium cannot tolerate. Route quit requests (Cmd-Q, dock menu, logout) through our
        /// own orderly shutdown instead.
        #[unsafe(method(terminate:))]
        unsafe fn terminate(&self, _sender: &AnyObject) {
            tracing::debug!("terminate: received");
            crate::request_quit();
        }
    }

    unsafe impl NSObjectProtocol for ErmineApplication {}

    unsafe impl CrAppProtocol for ErmineApplication {
        #[unsafe(method(isHandlingSendEvent))]
        unsafe fn _is_handling_send_event(&self) -> Bool {
            self.ivars().handling_send_event.get()
        }
    }

    unsafe impl CrAppControlProtocol for ErmineApplication {
        #[unsafe(method(setHandlingSendEvent:))]
        unsafe fn _set_handling_send_event(&self, handling: Bool) {
            self.ivars().handling_send_event.set(handling);
        }
    }

    unsafe impl CefAppProtocol for ErmineApplication {}
);

impl ErmineApplication {
    extern_methods! {
        #[unsafe(method(sharedApplication))]
        fn shared_application() -> objc2::rc::Retained<Self>;

        #[unsafe(method(setHandlingSendEvent:))]
        fn set_handling_send_event(&self, handling: bool);

        #[unsafe(method(isHandlingSendEvent))]
        fn is_handling_send_event(&self) -> bool;
    }
}

/// Must be called on the main thread before anything else (winit included) creates `NSApp`.
pub fn install_application() {
    let mtm = MainThreadMarker::new().expect("install_application must run on the main thread");
    let app = ErmineApplication::shared_application();
    assert!(
        NSApp(mtm).isKindOfClass(ErmineApplication::class()),
        "NSApp was created before ErmineApplication; CEF protocol conformance would be missing"
    );
    unsafe {
        let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        let _: () = msg_send![center, addObserver: &*app,
            selector: sel!(ermineWillFinishLaunching:),
            name: NSApplicationWillFinishLaunchingNotification,
            object: std::ptr::null::<AnyObject>()];
    }
    observe_wake(&app);
}

/// Wake, screens wake, session active (NSWorkspace's centre) and screen unlocked (the
/// distributed centre) call `ermineWoke:`. The names are the constants' own values.
fn observe_wake(app: &ErmineApplication) {
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let center: *mut AnyObject = msg_send![workspace, notificationCenter];
        for name in [
            "NSWorkspaceDidWakeNotification",
            "NSWorkspaceScreensDidWakeNotification",
            "NSWorkspaceSessionDidBecomeActiveNotification",
        ] {
            let name = NSString::from_str(name);
            let _: () = msg_send![center, addObserver: app,
                selector: sel!(ermineWoke:),
                name: &*name,
                object: std::ptr::null::<AnyObject>()];
        }
        let distributed: *mut AnyObject =
            msg_send![class!(NSDistributedNotificationCenter), defaultCenter];
        let name = NSString::from_str("com.apple.screenIsUnlocked");
        let _: () = msg_send![distributed, addObserver: app,
            selector: sel!(ermineWoke:),
            name: &*name,
            object: std::ptr::null::<AnyObject>()];
    }
}

const fn four_cc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

/// `GURL`/`GURL` (kInternetEventClass/kAEGetURL) and `aevt`/`odoc` (kAEOpenDocuments).
fn install_open_handlers(app: &ErmineApplication) {
    unsafe {
        let manager: *mut AnyObject =
            msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        for (class, id) in [(b"GURL", b"GURL"), (b"aevt", b"odoc")] {
            let _: () = msg_send![manager, setEventHandler: app,
                andSelector: sel!(ermineOpenURL:withReplyEvent:),
                forEventClass: four_cc(class),
                andEventID: four_cc(id)];
        }
        if crate::hidden_start() {
            let _: () = msg_send![manager, setEventHandler: app,
                andSelector: sel!(ermineReopen:withReplyEvent:),
                forEventClass: four_cc(b"aevt"),
                andEventID: four_cc(b"rapp")];
        }
    }
}

/// A hidden start being shown: from an accessory app (no Dock icon, never active) to a
/// regular one, and active, as a normal start is. A test instance
/// (`ERMINE_TEST_BACKGROUND`) stays an accessory app.
pub fn become_regular() {
    if crate::test_background() {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApp(mtm);
    let ok = app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    tracing::info!(regular = ok, "hidden: now a regular app");
}

/// The direct object (`----`) of an open event: the URL string of `GURL`, the file URLs
/// of `odoc` (a list, 1-based).
unsafe fn event_urls(event: &AnyObject) -> Vec<String> {
    unsafe {
        let direct: Option<Retained<AnyObject>> =
            msg_send![event, paramDescriptorForKeyword: four_cc(b"----")];
        let Some(direct) = direct else {
            return Vec::new();
        };
        let id: u32 = msg_send![event, eventID];
        if id != four_cc(b"odoc") {
            let url: Option<Retained<NSString>> = msg_send![&*direct, stringValue];
            return url.map(|u| u.to_string()).into_iter().collect();
        }
        let count: isize = msg_send![&*direct, numberOfItems];
        (1..=count)
            .filter_map(|i| {
                let item: Option<Retained<AnyObject>> = msg_send![&*direct, descriptorAtIndex: i];
                let url: Option<Retained<NSURL>> = msg_send![&*item?, fileURLValue];
                url?.absoluteString().map(|s| s.to_string())
            })
            .collect()
    }
}
