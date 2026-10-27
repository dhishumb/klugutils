//! Hints in the shell: `:hint` / `:hint-follow`, label drawing through the page script,
//! and the actions a fired hint performs. The decisions (labels, filtering, auto-follow)
//! live in `ermine_core::hints`; this file turns its effects into page calls, tabs,
//! clipboard writes and commands.

use super::*;
use ermine_core::hints::{
    AutoFollow, HintContext, HintEffect, HintElem, HintMode, HintSession, HintSettings, HintTarget,
    WordHinter,
};

/// The page-side script (`__ermine_hints`), prepended to every call so a fresh page gets
/// it installed; its own guard makes that idempotent.
pub(super) const HINTS_JS: &str = include_str!("../js/hints.js");

/// Chromium `cef_event_flags_t` bits for synthesized mouse events.
const EVENTFLAG_SHIFT_DOWN: u32 = 1 << 1;
const EVENTFLAG_CONTROL_DOWN: u32 = 1 << 2;
const EVENTFLAG_COMMAND_DOWN: u32 = 1 << 7;

/// A running hint session, bound to the tab it was started in.
pub struct Hinting {
    pub session: HintSession,
    pub tab: i32,
}

impl Shell {
    /// `:hint [--rapid] [--first] [--mode m] [--add-history] [group] [target] [args...]`.
    pub(super) fn cmd_hint(&mut self, args: &ermine_core::command::ParsedArgs) {
        let group = args.pos(0).unwrap_or("all").to_string();
        let target_name = args.pos(1).unwrap_or("normal");
        let Some(target) = HintTarget::parse(target_name) else {
            return self.error(format!(
                "hint: Invalid value {target_name} - expected one of: {}",
                HintTarget::ALL
                    .iter()
                    .map(|t| t.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        };
        let extra: Vec<String> = args.rest(2).to_vec();
        if !extra.is_empty() && !target.takes_args() {
            return self.error(format!(
                "Arguments are only allowed with target userscript/spawn/run/fill (got {})",
                extra.join(" ")
            ));
        }
        if target.takes_args()
            && extra.is_empty()
            && !matches!(target, HintTarget::Fill | HintTarget::Run)
        {
            return self.error(format!(
                "'args' argument needs a value for target {target_name}"
            ));
        }
        let rapid = args.flag("rapid");
        if rapid && !target.allows_rapid(self.core.config.get_bool("tabs.background")) {
            return self.error(format!(
                "Rapid hinting makes no sense with target {target_name}!"
            ));
        }
        let mut settings = self.hint_settings();
        if let Some(mode) = args.value("mode") {
            match HintMode::parse(mode) {
                Some(m) => settings.mode = m,
                None => {
                    return self.error(format!(
                        "hint: Invalid value {mode} - expected one of: number, letter, word"
                    ));
                }
            }
        }
        if self.core.modeman.mode == KeyMode::Hint {
            let _ = self.core.modeman.leave(KeyMode::Hint, "re-hinting", true);
            self.process_mode_events();
        }
        let url = self.state.url.clone();
        let selectors = match self.core.config.get_for("hints.selectors", Some(&url)) {
            Value::Dict(d) => d.into_iter().find(|(k, _)| *k == group).map(|(_, v)| v),
            _ => None,
        };
        let Some(selectors) = selectors else {
            return self.error(format!("No hint group {group}!"));
        };
        let selector = match selectors {
            Value::List(l) => l
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect::<Vec<_>>()
                .join(", "),
            Value::Str(s) => s,
            _ => return self.error(format!("Hint group {group} has no selectors")),
        };
        let ctx = HintContext {
            target,
            rapid,
            first: args.flag("first"),
            add_history: args.flag("add-history"),
            args: extra,
            baseurl: url,
        };
        let Some(tab) = self.current_id() else {
            return self.error("No tab to hint in".into());
        };
        let code = format!(
            "{HINTS_JS}\n__ermine_hints.find({}, true)",
            js_string(&selector)
        );
        self.eval_js_result(&code, move |s, result| match result {
            Ok(value) => s.hint_start(tab, ctx, settings, value),
            Err(e) => s.error(format!("hint: {e}")),
        });
    }

    /// `:hint-follow [--select] [keystring]`.
    pub(super) fn cmd_hint_follow(&mut self, select: bool, keystring: Option<&str>) {
        let Some(h) = &mut self.hinting else {
            return self.error("No hint to follow".into());
        };
        match h.session.follow_hint(select, keystring) {
            Ok(effects) => self.apply_hint_effects(effects),
            Err(e) => self.error(e),
        }
    }

    fn hint_settings(&self) -> HintSettings {
        let cfg = &self.core.config;
        HintSettings {
            mode: HintMode::parse(&cfg.get_string("hints.mode")).unwrap_or(HintMode::Letter),
            chars: cfg.get_string("hints.chars"),
            min_chars: cfg.get_int("hints.min_chars").max(1) as usize,
            scatter: cfg.get_bool("hints.scatter"),
            auto_follow: AutoFollow::parse(&cfg.get_string("hints.auto_follow")),
            auto_follow_timeout: cfg.get_int("hints.auto_follow_timeout").max(0) as u64,
            hide_unmatched_rapid_hints: cfg.get_bool("hints.hide_unmatched_rapid_hints"),
        }
    }

    /// The dictionary for word hints, read once per path.
    fn word_hinter(&mut self) -> Option<&WordHinter> {
        let path = self.core.config.get_string("hints.dictionary");
        if self.word_hinter.as_ref().is_none_or(|(p, _)| *p != path) {
            let hinter = match std::fs::read_to_string(&path) {
                Ok(text) => WordHinter::from_dictionary(&text),
                Err(e) => {
                    self.error(format!(
                        "Word hints requires reading the file at {path}: {e}"
                    ));
                    return None;
                }
            };
            self.word_hinter = Some((path, hinter));
        }
        self.word_hinter.as_ref().map(|(_, h)| h)
    }

    /// The page reported its hintable elements: build the session and enter hint mode.
    fn hint_start(
        &mut self,
        tab: i32,
        ctx: HintContext,
        settings: HintSettings,
        value: serde_json::Value,
    ) {
        if self.current_id() != Some(tab) {
            tracing::debug!("hint: tab changed while finding elements");
            return;
        }
        if let Some(e) = value.get("error").and_then(|e| e.as_str()) {
            return self.error(format!("hint: {e}"));
        }
        let elems: Vec<HintElem> = value
            .as_array()
            .map(|a| a.iter().filter_map(elem_from_json).collect())
            .unwrap_or_default();
        let words = if settings.mode == HintMode::Word {
            self.word_hinter().cloned()
        } else {
            None
        };
        match HintSession::new(ctx, settings, elems, words.as_ref()) {
            Ok((session, effects)) => {
                tracing::info!(
                    elems = session.elems().len(),
                    labels = ?session.labels().iter().map(|l| l.string.as_str()).collect::<Vec<_>>(),
                    "hints started"
                );
                let text = session.status_text();
                self.hinting = Some(Hinting { session, tab });
                // The labels are drawn for the first time here (full draw), the bindings set.
                self.apply_hint_effects(effects);
                self.state.message = Some(text);
                self.core
                    .modeman
                    .enter(KeyMode::Hint, "HintManager.start", false);
                self.process_mode_events();
                if let Some(h) = &mut self.hinting {
                    let effects = h.session.after_enter();
                    self.apply_hint_effects(effects);
                }
            }
            Err(e) => self.error(e),
        }
    }

    /// Hint mode's keystring changed (letter mode prefix, or a typed number).
    pub(super) fn hint_partial_key(&mut self, keystr: &str) {
        let Some(h) = &mut self.hinting else { return };
        let effects = h.session.handle_partial_key(keystr);
        self.apply_hint_effects(effects);
    }

    /// Number mode: the element-text filter changed.
    pub(super) fn hint_filter(&mut self, filter: &str) {
        let Some(h) = &mut self.hinting else { return };
        let effects = h.session.filter_hints(Some(filter));
        self.apply_hint_effects(effects);
    }

    /// Hint mode was left: remove the labels and forget the session.
    pub(super) fn hint_stop(&mut self) {
        if let Some(h) = self.hinting.take() {
            self.eval_js_in(h.tab, &format!("{HINTS_JS}\n__ermine_hints.stop()"));
            if self.state.message.as_deref() == Some(h.session.status_text().as_str()) {
                self.state.message = None;
            }
        }
    }

    fn apply_hint_effects(&mut self, effects: Vec<HintEffect>) {
        let mut redraw = false;
        for effect in effects {
            match effect {
                HintEffect::Bindings {
                    strings,
                    preserve_filter,
                } => {
                    let number = self
                        .hinting
                        .as_ref()
                        .is_some_and(|h| h.session.is_number_mode());
                    self.core
                        .modeman
                        .set_hint_strings(&strings, preserve_filter, number);
                    // Bindings changed: the labels need a full redraw (new strings).
                    self.hint_draw(true);
                    redraw = false;
                }
                HintEffect::Labels => redraw = true,
                HintEffect::Leave(reason) => {
                    if redraw {
                        self.hint_draw(false);
                        redraw = false;
                    }
                    let _ = self.core.modeman.leave(KeyMode::Hint, &reason, true);
                    self.process_mode_events();
                }
                HintEffect::InhibitNormal(ms) => {
                    if ms > 0 {
                        self.core
                            .modeman
                            .inhibit_normal(Duration::from_millis(ms), Instant::now());
                    }
                }
                HintEffect::Fire {
                    elem,
                    target,
                    rapid,
                    add_history,
                    args,
                    baseurl,
                    first_run,
                } => {
                    if redraw {
                        self.hint_draw(false);
                        redraw = false;
                    }
                    self.hint_fire(elem, target, rapid, add_history, &args, &baseurl, first_run);
                }
                HintEffect::Error(e) => self.error(e),
            }
        }
        if redraw {
            self.hint_draw(false);
        }
    }

    /// Push the labels to the page: `full` recreates them (new strings or positions),
    /// otherwise only text and visibility change.
    fn hint_draw(&mut self, full: bool) {
        let Some(h) = &self.hinting else { return };
        let uppercase = self.core.config.get_bool("hints.uppercase");
        let labels: Vec<serde_json::Value> = h
            .session
            .labels()
            .iter()
            .map(|l| {
                let text = if uppercase {
                    l.string.to_uppercase()
                } else {
                    l.string.clone()
                };
                serde_json::json!({
                    "id": h.session.elems()[l.elem].id,
                    "text": text,
                    "matched": l.matched,
                    "visible": l.active && l.visible,
                })
            })
            .collect();
        let labels = serde_json::Value::Array(labels).to_string();
        let match_fg = js_string(&self.core.config.get_string("colors.hints.match.fg"));
        let tab = h.tab;
        let code = if full {
            let css = js_string(&self.hint_label_css());
            format!("{HINTS_JS}\n__ermine_hints.draw({labels}, {css}, {match_fg})")
        } else {
            format!("{HINTS_JS}\n__ermine_hints.update({labels}, {match_fg})")
        };
        self.eval_js_in(tab, &code);
    }

    /// CSS for a label from `hints.*`, `colors.hints.*` and `fonts.hints`.
    fn hint_label_css(&self) -> String {
        let cfg = &self.core.config;
        let font = {
            let size = cfg.get_string("fonts.default_size");
            let family = cfg.get_str_list("fonts.default_family");
            let family = if family.is_empty() {
                "sans-serif".to_string()
            } else {
                family
                    .iter()
                    .map(|f| format!("\"{}\"", f.replace('"', "")))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            cfg.get_string("fonts.hints")
                .replace("default_size", &size)
                .replace("default_family", &family)
        };
        let padding = match cfg.get("hints.padding") {
            Value::Dict(d) => {
                let side = |name: &str| {
                    d.iter()
                        .find(|(k, _)| k == name)
                        .and_then(|(_, v)| v.as_int())
                        .unwrap_or(0)
                };
                format!(
                    "{}px {}px {}px {}px",
                    side("top"),
                    side("right"),
                    side("bottom"),
                    side("left")
                )
            }
            _ => "0 3px".into(),
        };
        format!(
            "font:{font};color:{fg};background:{bg};border:{border};padding:{padding};border-radius:{radius}px;",
            fg = cfg.get_string("colors.hints.fg"),
            bg = css_background(&cfg.get_string("colors.hints.bg")),
            border = cfg.get_string("hints.border"),
            radius = cfg.get_int("hints.radius").max(0),
        )
    }

    /// Act on a fired hint (`HintActions`).
    #[allow(clippy::too_many_arguments)]
    fn hint_fire(
        &mut self,
        elem: HintElem,
        target: HintTarget,
        rapid: bool,
        add_history: bool,
        args: &[String],
        baseurl: &str,
        first_run: bool,
    ) {
        let Some(tab) = self.current_id() else { return };
        tracing::info!(target = target.name(), tag = elem.tag, url = ?elem.url, rapid, "hint fired");
        let url_for = |elem: &HintElem| -> Result<String, String> {
            match &elem.url {
                Some(u) if !u.is_empty() => Ok(u.clone()),
                _ => Err("No suitable link found for this element.".into()),
            }
        };
        let _ = baseurl;
        match target {
            HintTarget::Normal | HintTarget::Current => {
                if target == HintTarget::Current {
                    self.hint_js(tab, &format!("removeBlankTarget({})", elem.id));
                }
                if elem.editable {
                    self.hint_js(tab, &format!("focus({})", elem.id));
                    if self.core.config.get_bool("input.insert_mode.auto_enter") {
                        self.core
                            .modeman
                            .enter(KeyMode::Insert, "clicking input", false);
                        self.process_mode_events();
                    }
                } else if elem.rect.width > 0.0 && elem.rect.height > 0.0 {
                    // A synthesized mouse click carries user activation, so `target=_blank`
                    // links and `window.open` handlers are not popup-blocked (a JS `click()`
                    // is; qutebrowser works around that with a QtWebEngine setting).
                    self.fake_click(&elem, 0, MouseButtonType::LEFT);
                } else {
                    self.hint_js(tab, &format!("click({})", elem.id));
                }
            }
            HintTarget::Tab | HintTarget::TabFg | HintTarget::TabBg | HintTarget::Window => {
                let background = match target {
                    HintTarget::Tab => self.core.config.get_bool("tabs.background"),
                    HintTarget::TabBg => true,
                    _ => false,
                };
                match url_for(&elem) {
                    Ok(url) if elem.is_link => {
                        let pos = self.new_tab_index(true);
                        self.open_tab(&url, background, pos);
                    }
                    _ => {
                        // Not a plain link: a modified click lets the page decide and
                        // `on_before_popup` turns the result into a tab.
                        let mut modifiers = if cfg!(target_os = "macos") {
                            EVENTFLAG_COMMAND_DOWN
                        } else {
                            EVENTFLAG_CONTROL_DOWN
                        };
                        if !background {
                            modifiers |= EVENTFLAG_SHIFT_DOWN;
                        }
                        self.fake_click(&elem, modifiers, MouseButtonType::LEFT);
                    }
                }
            }
            HintTarget::Hover => self.fake_hover(&elem),
            HintTarget::RightClick => self.fake_click(&elem, 0, MouseButtonType::RIGHT),
            HintTarget::Yank | HintTarget::YankPrimary => match url_for(&elem) {
                Ok(url) => {
                    let url = strip_password(&url);
                    let mut content = url.clone();
                    // Second and later yanks in rapid mode append to the clipboard.
                    if rapid
                        && !first_run
                        && let Ok(old) = clipboard_get()
                        && !old.is_empty()
                    {
                        content = format!("{old}\n{url}");
                    }
                    match clipboard_set(&content) {
                        Ok(()) => self.info(format!("Yanked URL to clipboard: {url}")),
                        Err(e) => self.error(format!("Clipboard: {e}")),
                    }
                    if add_history {
                        self.history.visit(&url, "");
                    }
                }
                Err(e) => self.error(e),
            },
            HintTarget::Run => match url_for(&elem) {
                Ok(url) => {
                    let text = hint_args(args, &url).join(" ");
                    if add_history {
                        self.history.visit(&url, "");
                    }
                    self.run_command_line(&text, None);
                }
                Err(e) => self.error(e),
            },
            HintTarget::Fill => match url_for(&elem) {
                Ok(url) => {
                    let text = hint_args(args, &url).join(" ");
                    if !text.starts_with(':') {
                        return self.error(format!("Invalid command text '{text}'."));
                    }
                    self.state.cmdline = text;
                    self.state.focus_cmdline = true;
                    self.core
                        .modeman
                        .enter(KeyMode::Command, "hint fill", false);
                    self.history_pos = None;
                    self.update_completion();
                    self.process_mode_events();
                }
                Err(e) => self.error(e),
            },
            HintTarget::Delete => self.hint_js(tab, &format!("remove({})", elem.id)),
            HintTarget::Download => match url_for(&elem) {
                Ok(url) => self.start_download(&url),
                Err(e) => self.error(e),
            },
            HintTarget::Spawn => {
                let url = elem.url.clone().unwrap_or_default();
                let args = hint_args(&args, &url);
                self.hint_spawn(&args);
            }
            HintTarget::Userscript => self.hint_userscript(tab, &elem, &args),
        }
    }

    fn hint_js(&self, tab: i32, call: &str) {
        self.eval_js_in(tab, &format!("{HINTS_JS}\n__ermine_hints.{call}"));
    }

    /// Where a synthesized mouse event goes: the element's centre, CSS px -> view DIPs.
    fn elem_view_point(&self, elem: &HintElem) -> Option<MouseEvent> {
        let host = self.host()?;
        let zoom = 1.2f64.powf(host.zoom_level());
        let (x, y) = elem.rect.center();
        Some(MouseEvent {
            x: (x * zoom).round() as i32,
            y: (y * zoom).round() as i32,
            modifiers: 0,
        })
    }

    fn fake_click(&mut self, elem: &HintElem, modifiers: u32, button: MouseButtonType) {
        let (Some(host), Some(mut ev)) = (self.host(), self.elem_view_point(elem)) else {
            return;
        };
        ev.modifiers = modifiers;
        host.send_mouse_move_event(Some(&ev), 0);
        host.send_mouse_click_event(Some(&ev), button, 0, 1);
        host.send_mouse_click_event(Some(&ev), button, 1, 1);
    }

    fn fake_hover(&mut self, elem: &HintElem) {
        let (Some(host), Some(ev)) = (self.host(), self.elem_view_point(elem)) else {
            return;
        };
        host.send_mouse_move_event(Some(&ev), 0);
    }
}

/// `HintContext.get_args`: `{hint-url}` in the extra arguments.
fn hint_args(args: &[String], url: &str) -> Vec<String> {
    args.iter().map(|a| a.replace("{hint-url}", url)).collect()
}

/// qutebrowser yanks URLs with the password removed (and `mailto:` without its scheme).
pub(super) fn strip_password(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("mailto:") {
        return rest.to_string();
    }
    match url::Url::parse(url) {
        Ok(mut u) if u.password().is_some() => {
            let _ = u.set_password(None);
            u.to_string()
        }
        _ => url.to_string(),
    }
}

/// `colors.hints.bg` defaults to a Qt gradient; translate the common vertical form to CSS,
/// pass anything else through as a CSS color.
fn css_background(value: &str) -> String {
    let Some(inner) = value
        .trim()
        .strip_prefix("qlineargradient(")
        .and_then(|s| s.strip_suffix(')'))
    else {
        return value.to_string();
    };
    // "x1:0, y1:0, x2:0, y2:1, stop:0 rgba(255, 247, 133, 0.8), stop:1 rgba(255, 197, 66, 0.8)"
    let mut stops = Vec::new();
    let mut rest = inner;
    while let Some(pos) = rest.find("stop:") {
        let after = &rest[pos + 5..];
        let (offset, color_rest) = match after.split_once(' ') {
            Some(p) => p,
            None => break,
        };
        let color_rest = color_rest.trim_start();
        let end = if color_rest.starts_with("rgb") {
            color_rest.find(')').map(|i| i + 1)
        } else {
            color_rest.find(',')
        }
        .unwrap_or(color_rest.len());
        let color = color_rest[..end].trim();
        let pct = offset.parse::<f64>().unwrap_or(0.0) * 100.0;
        stops.push(format!("{color} {pct:.0}%"));
        rest = &color_rest[end..];
    }
    if stops.is_empty() {
        return "#ffe066".to_string();
    }
    let direction = if inner.contains("x2:1") && !inner.contains("y2:1") {
        "to right"
    } else {
        "to bottom"
    };
    format!("linear-gradient({direction}, {})", stops.join(", "))
}

fn elem_from_json(v: &serde_json::Value) -> Option<HintElem> {
    let rect = v.get("rect")?;
    let f = |k: &str| rect.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
    Some(HintElem {
        id: v.get("id")?.as_u64()? as u32,
        tag: v
            .get("tag")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string(),
        text: v
            .get("text")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string(),
        attrs: v
            .get("attrs")
            .and_then(|a| a.as_object())
            .map(|o| {
                o.iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                    .collect()
            })
            .unwrap_or_default(),
        url: v.get("url").and_then(|u| u.as_str()).map(str::to_string),
        rect: ermine_core::hints::ElemRect {
            x: f("x"),
            y: f("y"),
            width: f("width"),
            height: f("height"),
        },
        editable: v.get("editable").and_then(|e| e.as_bool()).unwrap_or(false),
        is_link: v.get("link").and_then(|e| e.as_bool()).unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qt_gradient_to_css() {
        let css = css_background(
            "qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 rgba(255, 247, 133, 0.8), stop:1 rgba(255, 197, 66, 0.8))",
        );
        assert_eq!(
            css,
            "linear-gradient(to bottom, rgba(255, 247, 133, 0.8) 0%, rgba(255, 197, 66, 0.8) 100%)"
        );
        assert_eq!(css_background("#ff0"), "#ff0");
        assert_eq!(
            css_background("qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 red, stop:1 blue)"),
            "linear-gradient(to right, red 0%, blue 100%)"
        );
    }

    #[test]
    fn hint_url_args_and_password() {
        assert_eq!(
            hint_args(&[":open".into(), "{hint-url}".into()], "https://x.org/"),
            vec![":open", "https://x.org/"]
        );
        assert_eq!(
            strip_password("https://user:secret@x.org/p"),
            "https://user@x.org/p"
        );
        assert_eq!(strip_password("mailto:a@b.c"), "a@b.c");
    }
}
