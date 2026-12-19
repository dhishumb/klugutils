//! Site permissions (camera, microphone, screen sharing, notifications): which setting
//! decides a request and what the prompt asks, as qutebrowser's `feature_permission` does;
//! device APIs without UI (MIDI sysex) and Local Network Access are denied without asking.
//! The settings are `BoolAsk` with URL patterns, read for the requesting origin.

use crate::config::{Config, Value};

/// What a page asks for. CEF reports media as bits (`cef_media_access_permission_types_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    Audio,
    Video,
    AudioVideo,
    Desktop,
    DesktopAudio,
    Notifications,
}

/// `CEF_MEDIA_PERMISSION_*`.
pub const DEVICE_AUDIO: u32 = 1;
pub const DEVICE_VIDEO: u32 = 2;
pub const DESKTOP_AUDIO: u32 = 4;
pub const DESKTOP_VIDEO: u32 = 8;

impl Feature {
    /// The feature behind a media request; None for a request without known bits.
    pub fn from_media_bits(bits: u32) -> Option<Feature> {
        if bits & (DESKTOP_VIDEO | DESKTOP_AUDIO) != 0 {
            return Some(if bits & DESKTOP_AUDIO != 0 {
                Feature::DesktopAudio
            } else {
                Feature::Desktop
            });
        }
        match (bits & DEVICE_AUDIO != 0, bits & DEVICE_VIDEO != 0) {
            (true, true) => Some(Feature::AudioVideo),
            (true, false) => Some(Feature::Audio),
            (false, true) => Some(Feature::Video),
            (false, false) => None,
        }
    }

    pub fn setting(self) -> &'static str {
        match self {
            Feature::Audio => "content.media.audio_capture",
            Feature::Video => "content.media.video_capture",
            Feature::AudioVideo => "content.media.audio_video_capture",
            Feature::Desktop | Feature::DesktopAudio => "content.desktop_capture",
            Feature::Notifications => "content.notifications.enabled",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Feature::Audio => "access your microphone",
            Feature::Video => "access your camera",
            Feature::AudioVideo => "access your camera and microphone",
            Feature::Desktop => "capture your screen",
            Feature::DesktopAudio => "capture your screen and audio",
            Feature::Notifications => "show notifications",
        }
    }

    /// The yes/no question for `origin` (qutebrowser: "Allow the website at URL to ...?").
    pub fn question(self, origin: &str) -> String {
        let origin = origin.trim_end_matches('/');
        format!("Allow the website at {origin} to {}?", self.message())
    }
}

/// `CEF_PERMISSION_TYPE_*` bits of `on_show_permission_prompt` that Ermine decides.
pub const PROMPT_MIDI_SYSEX: u32 = 1 << 13;
pub const PROMPT_NOTIFICATIONS: u32 = 1 << 15;
/// Chromium's Local Network Access: a public page's request to an address on the local
/// network or on this computer (`LOCAL_NETWORK_ACCESS_DEPRECATED`, `LOCAL_NETWORK`,
/// `LOOPBACK_NETWORK`). Top-level navigations do not ask (an OAuth redirect to
/// `http://localhost` goes through); a page's `fetch` does.
pub const PROMPT_LOCAL_NETWORK: u32 = 1 << 25 | 1 << 26 | 1 << 27;
/// Requests Ermine has no UI for: MIDI with sysex (raw access to instruments, including
/// their firmware) and Local Network Access. Denied without a prompt, as no setting asks
/// for them; Alloy's default leaves the request waiting forever (measured for a fetch
/// from an https page to `http://localhost`: still pending after 20 s).
pub const PROMPT_DENIED: u32 = PROMPT_MIDI_SYSEX | PROMPT_LOCAL_NETWORK;

/// What to do with an `on_show_permission_prompt` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptAction {
    /// Deny at once (a device API without UI is part of it).
    Deny,
    /// `content.notifications.enabled` decides.
    Notifications,
    /// Not Ermine's: CEF's default handling (Alloy ignores it).
    Default,
}

pub fn prompt_action(requested: u32) -> PromptAction {
    if requested & PROMPT_DENIED != 0 {
        PromptAction::Deny
    } else if requested == PROMPT_NOTIFICATIONS {
        PromptAction::Notifications
    } else {
        PromptAction::Default
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
    Ask,
}

/// The setting's value for `origin`: `true` allows, `false` denies, `ask` (the default) asks.
pub fn decide(config: &Config, feature: Feature, origin: &str) -> Decision {
    match config.get_for(feature.setting(), Some(origin)) {
        Value::Bool(true) => Decision::Allow,
        Value::Bool(false) => Decision::Deny,
        _ => Decision::Ask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Scope;

    #[test]
    fn media_bits() {
        assert_eq!(Feature::from_media_bits(1), Some(Feature::Audio));
        assert_eq!(Feature::from_media_bits(2), Some(Feature::Video));
        assert_eq!(Feature::from_media_bits(3), Some(Feature::AudioVideo));
        assert_eq!(Feature::from_media_bits(8), Some(Feature::Desktop));
        assert_eq!(Feature::from_media_bits(12), Some(Feature::DesktopAudio));
        assert_eq!(Feature::from_media_bits(0), None);
        assert_eq!(
            Feature::AudioVideo.setting(),
            "content.media.audio_video_capture"
        );
        assert_eq!(Feature::DesktopAudio.setting(), "content.desktop_capture");
    }

    #[test]
    fn prompt_actions() {
        assert_eq!(prompt_action(PROMPT_MIDI_SYSEX), PromptAction::Deny);
        // Bundled with something else, the device part still denies the whole request.
        assert_eq!(
            prompt_action(PROMPT_MIDI_SYSEX | PROMPT_NOTIFICATIONS),
            PromptAction::Deny
        );
        assert_eq!(
            prompt_action(PROMPT_NOTIFICATIONS),
            PromptAction::Notifications
        );
        // Local Network Access (CEF 156: deprecated, local network, loopback), alone or
        // bundled: refused at once instead of left waiting.
        for bit in [1 << 25, 1 << 26, 1 << 27] {
            assert_eq!(prompt_action(bit), PromptAction::Deny, "{bit:#x}");
            assert_eq!(
                prompt_action(bit | PROMPT_NOTIFICATIONS),
                PromptAction::Deny
            );
        }
        assert_eq!(prompt_action(1 << 28), PromptAction::Default); // sensors
        assert_eq!(prompt_action(1 << 8), PromptAction::Default); // geolocation
        assert_eq!(prompt_action(0), PromptAction::Default);
    }

    #[test]
    fn question_text() {
        assert_eq!(
            Feature::AudioVideo.question("https://meet.example.com/"),
            "Allow the website at https://meet.example.com to access your camera and microphone?"
        );
    }

    #[test]
    fn decision_follows_setting_and_patterns() {
        let mut c = Config::new();
        let f = Feature::AudioVideo;
        assert_eq!(decide(&c, f, "https://a.example/"), Decision::Ask);
        c.set_str(f.setting(), "false", None, Scope::Auto).unwrap();
        assert_eq!(decide(&c, f, "https://a.example/"), Decision::Deny);
        c.load_toml(
            "[[pattern]]\nmatch = \"https://meet.example.com/*\"\n\"content.media.audio_video_capture\" = true\n",
            Scope::File,
        )
        .unwrap();
        assert_eq!(decide(&c, f, "https://meet.example.com/"), Decision::Allow);
        assert_eq!(decide(&c, f, "https://a.example/"), Decision::Deny);
        // Other features keep their own setting.
        assert_eq!(
            decide(&c, Feature::Video, "https://meet.example.com/"),
            Decision::Ask
        );
    }
}
