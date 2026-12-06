//! Link navigation, lynx's way through a page: `link-select next|prev` moves a highlight
//! through the elements `f` labels (the `all` hint group, `hint_group`), `link-follow`
//! follows it; Shift+Down, Shift+Up and Shift+Right by default, with Shift+Left as
//! `back`. The page keeps the highlight (`js/linknav.js`, on top of `js/hints.js`, in
//! Ermine's world, top document and its same-origin frames); the shell only asks it to
//! step, to describe the highlighted element, and acts as `f`'s plain target does.
//!
//! A focused text field keeps Shift+arrows for its selection: the mode manager leaves
//! them to the page (`ModeManager::field_keeps`, from Chromium's
//! `focus_on_editable_field`), and the page script checks the focus again.
//!
//! Nothing here reports a page-side failure: a page the script cannot handle answers null
//! and the key does nothing (debug log only).

use super::hints::{Button, ClickPoint, HINTS_JS, elem_from_json, opens_href, point_from_json};
use super::*;
use ermine_core::hints::HintElem;

/// The page-side script (`__ermine_linknav`), sent after `HINTS_JS` with every step.
pub(super) const LINKNAV_JS: &str = include_str!("../js/linknav.js");

/// What following the highlighted element does, decided as `f`'s plain target decides
/// (`hint_act`, `hint_click`).
#[derive(Debug, PartialEq)]
pub(super) enum FollowAction {
    /// A text field: focus it (and insert mode, per `input.insert_mode.auto_enter`).
    Focus,
    /// Topmost at its point: a synthesized mouse click there (user activation, so
    /// `target=_blank` and `window.open` are not popup-blocked).
    Click { x: f64, y: f64 },
    /// Covered, and a `target=_blank` link: open its URL as the click would have.
    Popup(String),
    /// Covered: the element's own `click()`.
    ScriptClick,
    /// Gone from the page since it was highlighted.
    Gone,
}

pub(super) fn follow_action(elem: &HintElem, point: Option<ClickPoint>) -> FollowAction {
    if elem.editable {
        return FollowAction::Focus;
    }
    let Some(p) = point else {
        return FollowAction::Gone;
    };
    if p.hit {
        return FollowAction::Click { x: p.x, y: p.y };
    }
    match elem
        .url
        .clone()
        .filter(|_| elem.is_link && opens_href(elem))
    {
        Some(url) if elem.attr("target") == Some("_blank") => FollowAction::Popup(url),
        _ => FollowAction::ScriptClick,
    }
}

impl Shell {
    /// `link-select [next|prev]` with a count: move the highlight.
    pub(super) fn cmd_link_select(&mut self, which: Option<&str>, count: usize) {
        let Some(pane) = self.current_id() else {
            return;
        };
        let url = self.state.url.clone();
        let (selector, rule) = match self.hint_group("all", &url) {
            Ok(found) => found,
            Err(e) => return self.error(format!("link-select: {e}")),
        };
        let dir = if which == Some("prev") { -1 } else { 1 };
        let selector = js_string(&selector);
        let count = count.max(1);
        let code = format!(
            "{HINTS_JS}\n{LINKNAV_JS}\n__ermine_linknav.step({dir}, {count}, {selector}, {rule})"
        );
        self.eval_js_result_in(pane, &code, move |s, result| match result {
            Ok(v) if v.is_object() => {
                tracing::debug!(%v, "link-select");
                if v.get("at").and_then(|a| a.as_i64()).is_some_and(|a| a >= 0) {
                    s.link_nav = Some(pane);
                }
            }
            Ok(_) => tracing::debug!("link-select: the page did not answer"),
            Err(e) => tracing::debug!("link-select: {e}"),
        });
    }

    /// `link-follow`: act on the highlighted element; nothing without one.
    pub(super) fn cmd_link_follow(&mut self) {
        let Some(pane) = self.current_id() else {
            return;
        };
        let code = "window.__ermine_linknav ? __ermine_linknav.follow() : null";
        self.eval_js_result_in(pane, code, move |s, result| {
            let v = match result {
                Ok(v) if v.is_object() => v,
                Ok(_) => return tracing::debug!("link-follow: no highlight"),
                Err(e) => return tracing::debug!("link-follow: {e}"),
            };
            if s.current_id() != Some(pane) {
                return tracing::debug!("link-follow: the tab changed");
            }
            let elem = elem_from_json(&v);
            let point = v.get("point").and_then(point_from_json);
            let action = follow_action(&elem, point);
            tracing::info!(tag = elem.tag, url = ?elem.url, ?action, "link followed");
            match action {
                FollowAction::Focus => {
                    s.eval_js_in(pane, "window.__ermine_linknav && __ermine_linknav.focus()");
                    if s.core.config.get_bool("input.insert_mode.auto_enter") {
                        s.core
                            .modeman
                            .enter(KeyMode::Insert, "following a field", false);
                        s.process_mode_events();
                    }
                }
                FollowAction::Click { x, y } => s.synth_mouse(pane, x, y, 0, Some(Button::Left)),
                FollowAction::Popup(url) => s.popup_requested(Some(pane), url, false, true),
                FollowAction::ScriptClick => {
                    s.eval_js_in(pane, "window.__ermine_linknav && __ermine_linknav.click()")
                }
                FollowAction::Gone => {}
            }
        });
    }

    /// A bare Escape reached the page: the highlight goes (the page may have navigated
    /// since, which took it already; the call is then a no-op).
    pub(super) fn link_nav_escape(&mut self) {
        if let Some(pane) = self.link_nav.take() {
            self.eval_js_in(pane, "window.__ermine_linknav && __ermine_linknav.clear()");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elem(tag: &str, attrs: &[(&str, &str)], url: Option<&str>) -> HintElem {
        HintElem {
            tag: tag.into(),
            attrs: attrs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            url: url.map(str::to_string),
            is_link: tag == "a",
            ..Default::default()
        }
    }

    fn at(x: f64, y: f64, hit: bool) -> Option<ClickPoint> {
        Some(ClickPoint { x, y, hit })
    }

    #[test]
    fn follow_does_what_f_does() {
        let link = elem("a", &[("href", "/a")], Some("https://x/a"));
        assert_eq!(
            follow_action(&link, at(5.0, 6.0, true)),
            FollowAction::Click { x: 5.0, y: 6.0 }
        );
        assert_eq!(
            follow_action(&link, at(5.0, 6.0, false)),
            FollowAction::ScriptClick
        );
        let blank = elem(
            "a",
            &[("href", "/b"), ("target", "_blank")],
            Some("https://x/b"),
        );
        assert_eq!(
            follow_action(&blank, at(1.0, 1.0, false)),
            FollowAction::Popup("https://x/b".into())
        );
        // `href="#"`: its handler decides, so the element's own click.
        let hash = elem(
            "a",
            &[("href", "#"), ("target", "_blank")],
            Some("https://x/#"),
        );
        assert_eq!(
            follow_action(&hash, at(1.0, 1.0, false)),
            FollowAction::ScriptClick
        );
        let button = elem("button", &[], None);
        assert_eq!(
            follow_action(&button, at(2.0, 3.0, true)),
            FollowAction::Click { x: 2.0, y: 3.0 }
        );
        let mut field = elem("input", &[("type", "text")], None);
        field.editable = true;
        assert_eq!(follow_action(&field, None), FollowAction::Focus);
        assert_eq!(follow_action(&link, None), FollowAction::Gone);
    }
}
