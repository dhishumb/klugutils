//! macOS glue: an `NSApplication` subclass that satisfies CEF's `CefAppProtocol`.
//!
//! CEF (Chromium) requires `NSApp` to implement `isHandlingSendEvent` / `setHandlingSendEvent:`
//! so it can detect nested event loops. winit 0.30 no longer subclasses `NSApplication`; it
//! swizzles `sendEvent:` on whatever class the shared application has. So we create our own
//! subclass *before* winit touches `NSApp`, and both cooperate: winit's swizzled `sendEvent:`
//! calls our original implementation, which maintains the CEF flag and calls `super`.

use cef::application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, define_class, extern_methods, msg_send,
    runtime::{AnyObject, Bool, NSObjectProtocol},
};
use objc2_app_kit::{NSApp, NSApplication, NSEvent};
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
    let _ = ErmineApplication::shared_application();
    assert!(
        NSApp(mtm).isKindOfClass(ErmineApplication::class()),
        "NSApp was created before ErmineApplication; CEF protocol conformance would be missing"
    );
}
