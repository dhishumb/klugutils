//! Site permissions: camera, microphone and screen sharing (`getUserMedia`,
//! `getDisplayMedia`) through `on_request_media_access_permission`, notifications through
//! `on_show_permission_prompt`, which also denies MIDI sysex without a prompt. The device
//! choosers (WebUSB, WebHID, Web Serial, Web Bluetooth) have no CEF callback; those APIs
//! are turned off (`hardening::DISABLED_BLINK_FEATURES`). `content.media.*`,
//! `content.desktop_capture` and `content.notifications.enabled` decide for the requesting
//! origin (`[[pattern]]` overrides apply); `ask` asks with a yes/no prompt, whose `--save`
//! (`Y`/`N`) keeps the answer for that origin in autoconfig.toml. Alloy's own handling
//! ignores the rest (the page's promise stays pending).

use super::*;
use ermine_core::permissions::{Decision, Feature, PromptAction, decide, prompt_action};

wrap_permission_handler! {
    pub(super) struct ErminePermissionHandler;

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0 };
            let origin = cef_str(requesting_origin);
            let Some(feature) = Feature::from_media_bits(requested_permissions) else {
                return 0;
            };
            tracing::info!(origin, requested_permissions, ?feature, "media access requested");
            let cb = ThreadSafe(cb.clone());
            shell_call(move |s| {
                s.permission_request(feature, origin, move |allow| {
                    // getUserMedia needs exactly the requested bits back.
                    cb.0.cont(if allow { requested_permissions } else { 0 })
                })
            });
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> ::std::os::raw::c_int {
            let origin = cef_str(requesting_origin);
            tracing::info!(origin, prompt_id, requested_permissions, "permission prompt");
            let Some(cb) = callback else { return 0 };
            match prompt_action(requested_permissions) {
                // A device API or Local Network Access, which Ermine has no UI for: no
                // prompt, no setting (Alloy's default would leave the request waiting).
                PromptAction::Deny => {
                    tracing::info!(origin, requested_permissions, "permission denied (no prompt for it)");
                    cb.cont(PermissionRequestResult::DENY);
                    return 1;
                }
                PromptAction::Notifications => {}
                // The rest keep Alloy's default (ignored).
                PromptAction::Default => return 0,
            }
            let cb = ThreadSafe(cb.clone());
            shell_call(move |s| {
                s.permission_request(Feature::Notifications, origin, move |allow| {
                    cb.0.cont(if allow {
                        PermissionRequestResult::ACCEPT
                    } else {
                        PermissionRequestResult::DENY
                    })
                })
            });
            1
        }
    }
}

impl Shell {
    /// Decide `feature` for `origin` from its setting, asking when it says `ask`.
    fn permission_request(
        &mut self,
        feature: Feature,
        origin: String,
        answer: impl FnOnce(bool) + Send + 'static,
    ) {
        match decide(&self.core.config, feature, &origin) {
            Decision::Allow => answer(true),
            Decision::Deny => {
                self.info(format!(
                    "{} denied {origin} ({} = false)",
                    feature_name(feature),
                    feature.setting()
                ));
                answer(false)
            }
            Decision::Ask => self.ask_yesno(
                feature.question(&origin),
                false,
                Box::new(move |s, yes| {
                    if std::mem::take(&mut s.prompt_save) {
                        s.save_permission(feature, &origin, yes);
                    }
                    answer(yes)
                }),
            ),
        }
    }

    /// `prompt-accept --save`: `:set -u ORIGIN/* SETTING yes|no`, written to autoconfig.toml.
    fn save_permission(&mut self, feature: Feature, origin: &str, allow: bool) {
        let pattern = format!("{}/*", origin.trim_end_matches('/'));
        let result = UrlPattern::parse(&pattern)
            .map_err(|e| e.to_string())
            .and_then(|pat| {
                self.core
                    .config
                    .set(
                        feature.setting(),
                        Value::Bool(allow),
                        Some(&pat),
                        Scope::Auto,
                    )
                    .map_err(|e| e.to_string())
            });
        match result {
            Ok(()) => {
                self.persist_config();
                self.info(format!(
                    "Saved {} = {allow} for {pattern}",
                    feature.setting()
                ));
            }
            Err(e) => self.error(format!("Could not save the answer: {e}")),
        }
    }
}

fn feature_name(f: Feature) -> &'static str {
    match f {
        Feature::Audio => "Microphone",
        Feature::Video => "Camera",
        Feature::AudioVideo => "Camera and microphone",
        Feature::Desktop | Feature::DesktopAudio => "Screen sharing",
        Feature::Notifications => "Notifications",
    }
}
