//! How far Ermine supports each setting. `UNSUPPORTED` lists the settings it accepts, so a
//! qutebrowser configuration loads unchanged, but does not act on: setting one with `:set`
//! warns, `ermine --check-config` lists it, `docs/reference/SETTINGS.md` and the `:set`
//! completion mark it. A test scans the sources so the list stays true both ways: a
//! setting the code never reads must be here, and one listed here must not be read
//! anywhere. `AT_STARTUP` and `NEW_TABS` are the settings that apply later than at once.

/// `(why, names)`: why the settings in the group have no effect.
pub const UNSUPPORTED: &[(&str, &[&str])] = &[
    (
        "Qt only: Ermine runs Chromium through CEF, not QtWebEngine",
        &[
            "backend",
            "qt.args",
            "qt.environ",
            "qt.force_software_rendering",
            "qt.force_platform",
            "qt.force_platformtheme",
            "qt.chromium.sandboxing",
            "qt.chromium.experimental_web_platform_features",
            "qt.highdpi",
            "qt.workarounds.remove_service_workers",
            "qt.workarounds.locale",
            "qt.workarounds.disable_accelerated_2d_canvas",
            "qt.workarounds.disable_hangouts_extension",
            "qt.workarounds.disable_accessibility",
            "content.proxy_dns_requests",
            "content.unknown_url_scheme_policy",
            "content.notifications.presenter",
            "window.transparent",
        ],
    ),
    (
        "QtWebKit only",
        &[
            "content.frame_flattening",
            "content.cache.maximum_pages",
            "content.javascript.modal_dialog",
            "zoom.text_only",
        ],
    ),
    (
        "Chromium no longer has the feature",
        &[
            "content.xss_auditing",
            "content.cache.appcache",
            "content.plugins",
            "input.insert_mode.plugins",
        ],
    ),
    (
        "qutebrowser's own machinery, which Ermine does not have",
        &[
            "hints.find_implementation",
            "input.escape_quits_reporter",
            "fonts.debug_console",
            "content.site_specific_quirks.enabled",
            "content.site_specific_quirks.skip",
            "content.pdfjs",
            "logging.level.ram",
            "logging.level.console",
        ],
    ),
    (
        "Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the \
         completion scrollbar and match highlighting, URL colours for a hovered link, an error \
         or a warning, a prompt box)",
        &[
            "colors.completion.item.selected.match.fg",
            "colors.completion.match.fg",
            "colors.completion.scrollbar.fg",
            "colors.completion.scrollbar.bg",
            "colors.prompts.border",
            "colors.statusbar.progress.bg",
            "colors.statusbar.url.error.fg",
            "colors.statusbar.url.hover.fg",
            "colors.statusbar.url.warn.fg",
            "colors.tabs.indicator.start",
            "colors.tabs.indicator.stop",
            "colors.tabs.indicator.error",
            "colors.tabs.indicator.system",
        ],
    ),
    (
        "Chromium draws tooltips and context menus in the system's colours",
        &[
            "colors.tooltip.bg",
            "colors.tooltip.fg",
            "colors.contextmenu.menu.bg",
            "colors.contextmenu.menu.fg",
            "colors.contextmenu.selected.bg",
            "colors.contextmenu.selected.fg",
            "colors.contextmenu.disabled.bg",
            "colors.contextmenu.disabled.fg",
        ],
    ),
    (
        "Ermine's tab bar, status bar, completion and prompts do not read it yet",
        &[
            "fonts.completion.entry",
            "fonts.completion.category",
            "fonts.tooltip",
            "fonts.contextmenu",
            "fonts.downloads",
            "fonts.keyhint",
            "fonts.messages.error",
            "fonts.messages.info",
            "fonts.messages.warning",
            "fonts.prompts",
            "fonts.statusbar",
            "fonts.tabs.selected",
            "fonts.tabs.unselected",
            "statusbar.show",
            "statusbar.padding",
            "statusbar.position",
            "statusbar.widgets",
            "tabs.close_mouse_button",
            "tabs.close_mouse_button_on_bar",
            "tabs.favicons.scale",
            "tabs.favicons.show",
            "tabs.mousewheel_switching",
            "tabs.padding",
            "tabs.title.alignment",
            "tabs.title.elide",
            "tabs.title.format",
            "tabs.title.format_pinned",
            "tabs.width",
            "tabs.min_width",
            "tabs.max_width",
            "tabs.indicator.width",
            "tabs.indicator.padding",
            "tabs.pinned.shrink",
            "tabs.tooltips",
            "completion.quick",
            "completion.scrollbar.width",
            "completion.scrollbar.padding",
            "completion.timestamp_format",
            "completion.delay",
            "completion.min_chars",
            "completion.open_categories",
            "completion.favorite_paths",
            "keyhint.radius",
            "prompt.radius",
            "prompt.filebrowser",
            "messages.timeout",
            "scrolling.bar",
            "window.title_format",
        ],
    ),
    (
        "Chromium's forced dark mode runs with its own defaults",
        &[
            "colors.webpage.darkmode.algorithm",
            "colors.webpage.darkmode.contrast",
            "colors.webpage.darkmode.policy.images",
            "colors.webpage.darkmode.policy.page",
            "colors.webpage.darkmode.threshold.foreground",
            "colors.webpage.darkmode.threshold.background",
        ],
    ),
    (
        "not implemented in Ermine yet",
        &[
            "history_gap_interval",
            "changelog_after_upgrade",
            "search.wrap",
            "new_instance_open_target_window",
            "session.lazy_restore",
            "content.canvas_reading",
            "content.fullscreen.window",
            "content.fullscreen.overlay_timeout",
            "content.dns_prefetch",
            "content.geolocation",
            "content.mouse_lock",
            "content.headers.custom",
            "content.headers.referer",
            "content.javascript.log",
            "content.javascript.log_message.levels",
            "content.javascript.log_message.excludes",
            "content.javascript.legacy_touch_events",
            "content.local_content_can_access_remote_urls",
            "content.local_content_can_access_file_urls",
            "content.notifications.show_origin",
            "content.persistent_storage",
            "content.print_element_backgrounds",
            "content.private_browsing",
            "content.register_protocol_handler",
            "downloads.prevent_mixed_content",
            "editor.encoding",
            "input.links_included_in_focus_chain",
            "input.mouse.back_forward_buttons",
            "input.mouse.rocker_gestures",
            "input.spatial_navigation",
            "input.media_keys",
            "input.mode_override",
            "tabs.new_position.stacking",
            "tabs.tabs_are_windows",
            "tabs.pinned.frozen",
            "zoom.mouse_divider",
        ],
    ),
];

/// Settings Ermine reads only when it starts: Chromium takes them as command-line
/// switches (`early.rs`).
pub const AT_STARTUP: &[&str] = &[
    "content.autoplay",
    "scrolling.smooth",
    "content.prefers_reduced_motion",
    "content.webrtc_ip_handling_policy",
    "content.cache.size",
    "content.hyperlink_auditing",
    "content.headers.accept_language",
    "qt.chromium.process_model",
    "qt.chromium.low_end_device_mode",
];

/// Settings a tab's browser takes when it is created (CEF's `BrowserSettings` are fixed
/// for its life), and the window ones a new window takes.
pub const NEW_TABS: &[&str] = &[
    "content.webgl",
    "content.javascript.clipboard",
    "content.javascript.can_close_tabs",
    "content.local_storage",
    "content.mute",
    "colors.webpage.bg",
    "window.hide_decoration",
];

/// When a change of `name` takes effect, for the settings that do not apply at once.
pub fn applies(name: &str) -> Option<&'static str> {
    if AT_STARTUP.contains(&name) {
        Some("after a restart")
    } else if NEW_TABS.contains(&name) {
        Some("in tabs and windows opened from now on")
    } else {
        None
    }
}

/// Why `name` has no effect in Ermine, `None` for a setting Ermine reads (or no setting).
pub fn reason(name: &str) -> Option<&'static str> {
    UNSUPPORTED
        .iter()
        .find(|(_, names)| names.contains(&name))
        .map(|(why, _)| *why)
}

/// The warning for setting `name`, `None` for a setting Ermine reads.
pub fn warning(name: &str) -> Option<String> {
    reason(name).map(|why| {
        format!(
            "{name} is accepted for qutebrowser compatibility but has no effect in Ermine ({why})"
        )
    })
}

/// Every listed name, in list order.
pub fn names() -> impl Iterator<Item = &'static str> {
    UNSUPPORTED
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SETTINGS;
    use std::path::{Path, PathBuf};

    #[test]
    fn every_name_is_a_setting_once() {
        let mut seen = std::collections::HashSet::new();
        for name in names() {
            assert!(crate::config::spec(name).is_some(), "{name} is no setting");
            assert!(seen.insert(name), "{name} is listed twice");
        }
        for name in AT_STARTUP.iter().chain(NEW_TABS) {
            assert!(crate::config::spec(name).is_some(), "{name} is no setting");
            assert!(reason(name).is_none(), "{name} is applied and unsupported");
        }
        assert_eq!(applies("scrolling.smooth"), Some("after a restart"));
        assert_eq!(applies("tabs.position"), None);
    }

    #[test]
    fn warning_text() {
        assert_eq!(
            warning("qt.args").as_deref(),
            Some(
                "qt.args is accepted for qutebrowser compatibility but has no effect in \
                 Ermine (Qt only: Ermine runs Chromium through CEF, not QtWebEngine)"
            )
        );
        assert_eq!(warning("tabs.position"), None);
        assert_eq!(warning("nope"), None);
    }

    /// The Rust and JavaScript sources of the core and the app, without `settings.rs`
    /// (every name), `defaults.rs` (bindings name settings they toggle), this file, and
    /// each file's tests.
    fn sources() -> String {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).expect("read source dir").flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs" || x == "js") {
                    out.push(p);
                }
            }
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        for krate in ["ermine-core", "ermine-app"] {
            walk(&root.join(krate).join("src"), &mut files);
        }
        let mut text = String::new();
        for p in files {
            let name = p.file_name().unwrap().to_string_lossy();
            if ["settings.rs", "defaults.rs", "support.rs"].contains(&name.as_ref()) {
                continue;
            }
            let src = std::fs::read_to_string(&p).expect("read source");
            let src = match src.find("#[cfg(test)]") {
                Some(i) => &src[..i],
                None => &src[..],
            };
            text.push_str(src);
            text.push('\n');
        }
        text
    }

    #[test]
    fn the_list_matches_what_the_code_reads() {
        let src = sources();
        let mut unread = Vec::new();
        let mut listed_but_read = Vec::new();
        for s in SETTINGS {
            let read = src.contains(&format!("\"{}\"", s.name));
            match (read, reason(s.name).is_some()) {
                (false, false) => unread.push(s.name),
                (true, true) => listed_but_read.push(s.name),
                _ => {}
            }
        }
        assert!(
            unread.is_empty(),
            "settings no code reads: implement them or list them in UNSUPPORTED: {unread:?}"
        );
        assert!(
            listed_but_read.is_empty(),
            "settings in UNSUPPORTED that the code reads: take them off the list: \
             {listed_but_read:?}"
        );
    }
}
