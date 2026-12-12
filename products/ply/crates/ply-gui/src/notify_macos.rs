//! Plyterm's own desktop notices on macOS: the UserNotifications
//! framework (`UNUserNotificationCenter`), so a banner says Plyterm, has
//! its icon, and is switched under Plyterm in System Settings ›
//! Notifications. What to post and when is `notify`'s; this only talks
//! to the framework.
//!
//! The framework belongs to an app: in a process with no bundle (a
//! `target/release` build, the bare layout) `currentNotificationCenter`
//! throws an Objective-C exception, which would abort the window. So a
//! center is only made when the main bundle has an identifier, and the
//! call is caught anyway. Every call here returns at once; the framework
//! answers on a queue of its own, into the `Sink`, which hands the
//! answer to the event loop.

use std::panic::AssertUnwindSafe;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};

use crate::notify::{Native, NoticeEvent, Request, Sink, banner, pane_of};

define_class!(
    /// Shows Plyterm's banners while Plyterm is the frontmost app (by
    /// default macOS shows none for it, and a notice is for a pane in
    /// another tab, often of the frontmost window), and takes the click.
    #[unsafe(super(NSObject))]
    #[thread_kind = AllocAnyThread]
    #[name = "PlyNoticeDelegate"]
    #[ivars = Sink]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            // Sound only plays when the notice carries one (`[notify] sound`).
            handler.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            handler: &block2::DynBlock<dyn Fn()>,
        ) {
            let id = response.notification().request().identifier().to_string();
            if let Some(pane) = pane_of(&id) {
                (self.ivars())(NoticeEvent::Clicked(pane));
            }
            handler.call(());
        }
    }
);

impl Delegate {
    fn new(sink: Sink) -> Retained<Self> {
        let this = Self::alloc().set_ivars(sink);
        // SAFETY: NSObject's `init` on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

/// Plyterm's notification center, with its delegate.
pub struct Center {
    center: Retained<UNUserNotificationCenter>,
    /// The center holds its delegate weakly: this keeps it alive.
    _delegate: Retained<Delegate>,
    sink: Sink,
}

/// Is the main bundle an app with an identifier? A binary with an
/// embedded Info.plist has an identifier and no app: the framework
/// throws for it all the same.
fn is_app(bundle_path: &str, identifier: Option<&str>) -> bool {
    identifier.is_some_and(|id| !id.is_empty())
        && std::path::Path::new(bundle_path)
            .extension()
            .is_some_and(|e| e == "app")
}

/// Is this process an app with a bundle identifier (Plyterm.app)?
fn bundled() -> bool {
    objc2::exception::catch(|| {
        let main = NSBundle::mainBundle();
        let id = main.bundleIdentifier().map(|s| s.to_string());
        is_app(&main.bundlePath().to_string(), id.as_deref())
    })
    .unwrap_or(false)
}

impl Center {
    /// The center, when this process is Plyterm.app and the framework
    /// gives one; `None` otherwise (notices then go by `osascript`).
    pub fn new(sink: Sink) -> Option<Self> {
        // The bundle check is the guard that matters: unbundled, the
        // framework throws inside a `dispatch_once`, and libdispatch ends
        // the process on an exception there before `catch` sees it
        // (measured: the test binary aborts). The catch is for anything
        // else it may throw.
        if !bundled() {
            tracing::debug!("desktop notices: no app bundle, osascript");
            return None;
        }
        let center = match objc2::exception::catch(
            UNUserNotificationCenter::currentNotificationCenter,
        ) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(exception = ?e, "desktop notices: no notification center, osascript");
                return None;
            }
        };
        let delegate = Delegate::new(sink.clone());
        let set = objc2::exception::catch(AssertUnwindSafe(|| {
            center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        }));
        if let Err(e) = set {
            tracing::warn!(exception = ?e, "desktop notices: delegate refused, osascript");
            return None;
        }
        Some(Self {
            center,
            _delegate: delegate,
            sink,
        })
    }

    /// Run `f` on the center, an exception logged and dropped. Returns
    /// whether it ran (when it threw, no completion handler will).
    fn guarded(&self, what: &str, f: impl FnOnce(&UNUserNotificationCenter)) -> bool {
        match objc2::exception::catch(AssertUnwindSafe(|| f(&self.center))) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(exception = ?e, what, "desktop notices: the center threw");
                false
            }
        }
    }
}

fn status_answer(status: UNAuthorizationStatus) -> Option<bool> {
    if status == UNAuthorizationStatus::NotDetermined {
        None
    } else {
        Some(status != UNAuthorizationStatus::Denied)
    }
}

fn describe(err: *mut NSError) -> Option<String> {
    // SAFETY: the framework passes nil or a live NSError for the duration
    // of the completion handler.
    unsafe { err.as_ref() }
        .map(|e| format!("{} {}: {}", e.domain(), e.code(), e.localizedDescription()))
}

impl Native for Center {
    fn ask(&self) {
        let sink = self.sink.clone();
        let done = RcBlock::new(move |granted: Bool, err: *mut NSError| {
            if let Some(e) = describe(err) {
                tracing::info!(error = %e, "desktop notices: permission not given");
            }
            sink(NoticeEvent::Authorized(Some(granted.as_bool())));
        });
        let asked = self.guarded("ask", |c| {
            c.requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                &done,
            )
        });
        // No answer will come: take it as a no, so nothing waits for one.
        if !asked {
            (self.sink)(NoticeEvent::Authorized(Some(false)));
        }
    }

    fn read_settings(&self) {
        let sink = self.sink.clone();
        let done = RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
            // SAFETY: the framework passes a live settings object for the
            // duration of the completion handler.
            let status = unsafe { settings.as_ref() }.authorizationStatus();
            sink(NoticeEvent::Authorized(status_answer(status)));
        });
        let read = self.guarded("read settings", |c| {
            c.getNotificationSettingsWithCompletionHandler(&done)
        });
        // No answer will come: forget the old one, so the next notice asks.
        if !read {
            (self.sink)(NoticeEvent::Authorized(None));
        }
    }

    fn post(&self, r: &Request) {
        let b = banner(&r.text);
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&b.title));
        content.setSubtitle(&NSString::from_str(&b.subtitle));
        content.setBody(&NSString::from_str(&b.body));
        if r.sound {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&r.id),
            &content,
            None,
        );
        let sink = self.sink.clone();
        let failed = r.clone();
        let done = RcBlock::new(move |err: *mut NSError| {
            if let Some(e) = describe(err) {
                tracing::info!(error = %e, "desktop notices: Plyterm's banner refused, osascript");
                sink(NoticeEvent::Failed(failed.clone()));
            }
        });
        let posted = self.guarded("post", |c| {
            c.addNotificationRequest_withCompletionHandler(&request, Some(&done))
        });
        if !posted {
            (self.sink)(NoticeEvent::Failed(r.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// A test binary has no bundle: no center is made, so the framework
    /// (which would abort this process) is never touched. Nothing here
    /// asks for permission or posts anything.
    #[test]
    fn unbundled_has_no_center() {
        assert!(!bundled());
        let sink: Sink = Arc::new(|_| {});
        assert!(Center::new(sink).is_none());
    }

    #[test]
    fn only_an_app_with_an_identifier_is_bundled() {
        let app = "/Applications/Plyterm.app";
        assert!(is_app(app, Some("com.dhishumb.plyterm")));
        assert!(!is_app(app, None));
        assert!(!is_app(app, Some("")));
        // A bare binary's main bundle is its folder; an embedded
        // Info.plist gives it an identifier, and still no app.
        assert!(!is_app("/Users/u/.local/bin", Some("com.dhishumb.plyterm")));
        assert!(!is_app("/x/target/release", None));
    }

    #[test]
    fn what_the_settings_say() {
        assert_eq!(status_answer(UNAuthorizationStatus::NotDetermined), None);
        assert_eq!(status_answer(UNAuthorizationStatus::Denied), Some(false));
        assert_eq!(status_answer(UNAuthorizationStatus::Authorized), Some(true));
        assert_eq!(
            status_answer(UNAuthorizationStatus::Provisional),
            Some(true)
        );
        assert_eq!(status_answer(UNAuthorizationStatus::Ephemeral), Some(true));
    }
}
