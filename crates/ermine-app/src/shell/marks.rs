//! Scroll marks (`set-mark`/`jump-mark`, `m`/`` ` `` keys), `:screenshot` through DevTools,
//! `:insert-text`, and the insert-mode signals the page script (`js/insert.js`) sends.

use super::*;

pub(super) const INSERT_JS: &str = include_str!("../js/insert.js");

/// A saved scroll position: the page URL (without fragment) and the offsets.
#[derive(Debug, Clone)]
pub struct Mark {
    pub url: String,
    pub x: f64,
    pub y: f64,
}

fn mark_url(url: &str) -> String {
    url.split('#').next().unwrap_or("").to_string()
}

/// Decode standard base64 (DevTools screenshots); invalid input yields None.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' => continue,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

impl Shell {
    /// `set-mark KEY`: remember the scroll position (lowercase: for this page; uppercase:
    /// global, remembers the page too).
    pub(super) fn cmd_set_mark(&mut self, key: &str) {
        let key = key.to_string();
        let url = self.state.url.clone();
        self.eval_js_result("[window.scrollX, window.scrollY]", move |s, result| {
            let (x, y) = match result {
                Ok(serde_json::Value::Array(v)) if v.len() == 2 => {
                    (v[0].as_f64().unwrap_or(0.0), v[1].as_f64().unwrap_or(0.0))
                }
                _ => (0.0, 0.0),
            };
            let global = key.chars().next().is_some_and(|c| c.is_uppercase());
            let id = if global {
                key.clone()
            } else {
                format!("{}\n{}", mark_url(&url), key)
            };
            s.marks.insert(
                id,
                Mark {
                    url: mark_url(&url),
                    x,
                    y,
                },
            );
            s.info(format!("Mark {key} set"));
        });
    }

    /// `jump-mark KEY`: scroll back (a global mark on another page opens that page first).
    pub(super) fn cmd_jump_mark(&mut self, key: &str) {
        let global = key.chars().next().is_some_and(|c| c.is_uppercase());
        let here = mark_url(&self.state.url);
        let id = if global {
            key.to_string()
        } else {
            format!("{here}\n{key}")
        };
        let Some(mark) = self.marks.get(&id).cloned() else {
            return self.error(format!("Mark {key} is not set"));
        };
        if mark.url != here {
            // Scroll once the page has loaded (`pending_mark` is consumed on load end).
            self.pending_mark = Some((mark.x, mark.y));
            self.navigate(&mark.url);
            return;
        }
        self.eval_js(&format!("window.scrollTo({}, {})", mark.x, mark.y));
    }

    /// The tab finished loading: apply a mark jump that was waiting for the page.
    pub(super) fn apply_pending_mark(&mut self) {
        if let Some((x, y)) = self.pending_mark.take() {
            self.eval_js(&format!("window.scrollTo({x}, {y})"));
        }
    }

    /// `screenshot FILENAME [--rect WxH+X+Y] [--force]` via DevTools `Page.captureScreenshot`.
    pub(super) fn cmd_screenshot(&mut self, filename: &str, rect: Option<&str>, force: bool) {
        let path = std::path::PathBuf::from(crate::process::expand_user(filename));
        if path.exists() && !force {
            return self.error(format!(
                "File {} already exists (use --force to overwrite)",
                path.display()
            ));
        }
        let mut params = serde_json::json!({"format": "png"});
        if let Some(r) = rect {
            // WxH+X+Y
            let parsed = r.split_once('x').and_then(|(w, rest)| {
                let mut it = rest.split('+');
                let h = it.next()?;
                let x = it.next()?;
                let y = it.next()?;
                Some((
                    w.parse::<f64>().ok()?,
                    h.parse::<f64>().ok()?,
                    x.parse::<f64>().ok()?,
                    y.parse::<f64>().ok()?,
                ))
            });
            match parsed {
                Some((w, h, x, y)) => {
                    params["clip"] =
                        serde_json::json!({"x": x, "y": y, "width": w, "height": h, "scale": 1});
                }
                None => return self.error(format!("Invalid rectangle {r}: expected WxH+X+Y")),
            }
        }
        let Some(tab_id) = self.current_id() else {
            return self.error("No tab".into());
        };
        self.devtools_call_in(
            tab_id,
            "Page.captureScreenshot",
            params,
            move |s, result| {
                let data = result
                    .ok()
                    .and_then(|v| v.get("data").and_then(|d| d.as_str()).map(str::to_string))
                    .and_then(|b| base64_decode(&b));
                match data {
                    Some(bytes) => match std::fs::write(&path, bytes) {
                        Ok(()) => s.info(format!("Screenshot saved to {}", path.display())),
                        Err(e) => s.error(format!("Could not write {}: {e}", path.display())),
                    },
                    None => s.error("screenshot: the page returned no image".into()),
                }
            },
        );
    }

    /// `insert-text TEXT`: type into the focused editable element, in the document the
    /// keyboard focus is in (a frame's, of another site too: `eval_focused`).
    pub(super) fn cmd_insert_text(&mut self, text: &str) {
        let Some(pane) = self.current_id() else {
            return self.error("No element focused!".into());
        };
        let text = serde_json::to_string(text).unwrap_or_default();
        let code: framemap::FocusedCode = Rc::new(move |outer| {
            format!(
                "{}\n(function(t,outer){{var w=window,el;\
                 for(;;){{el=w.document.activeElement;\
                 while(el&&el.shadowRoot&&el.shadowRoot.activeElement)el=el.shadowRoot.activeElement;\
                 if(!el||!/^I?FRAME$/.test(el.tagName))break;\
                 var d=null;try{{d=el.contentDocument;}}catch(e){{}}\
                 if(!d){{if(outer)break;return{{remote:__ermine_frames.tag(el)}};}}\
                 w=d.defaultView;}}\
                 if(!el||!(el.isContentEditable||/^(INPUT|TEXTAREA)$/.test(el.tagName)))return false;\
                 var doc=w.document;\
                 if(doc.execCommand)doc.execCommand('insertText',false,t);\
                 else{{var s=el.selectionStart||0;el.value=el.value.slice(0,s)+t+el.value.slice(el.selectionEnd||s);}}\
                 return true;}})({text},{outer})",
                framemap::FRAMES_JS
            )
        });
        self.eval_focused(
            pane,
            None,
            code,
            true,
            Box::new(|s, _at, result| match result {
                Ok(serde_json::Value::Bool(true)) => {}
                Ok(_) => s.error("No element focused!".into()),
                Err(e) => s.error(format!("insert-text: {e}")),
            }),
        );
    }

    /// A `__ermine:` console message from the page script in `browser` (UI thread, via
    /// `shell_call`): insert-mode signals, and `wheel:x:y:dx:dy` from `js/scroll.js` on a
    /// PDF (Chromium's viewer scrolls in a frame page scripts cannot reach, so the scroll
    /// commands become a DevTools mouse wheel there). Any page can send these; the worst
    /// it gets is its own pane scrolled.
    pub(super) fn page_signal(&mut self, browser: i32, signal: &str) {
        // The safety scripts' reports come from any pane, current or not.
        if self.safety_signal(browser, signal) {
            return;
        }
        // A login was submitted in some document of the pane (`passwords.rs` reads it).
        if signal == "pw:submitted" {
            return self.password_submitted(browser);
        }
        self.with_browser_window(Some(browser), |s| {
            if s.current_id() != Some(browser) {
                return;
            }
            if let Some(args) = signal.strip_prefix("wheel:") {
                let v: Vec<f64> = args
                    .split(':')
                    .filter_map(|n| n.parse::<f64>().ok())
                    .filter(|n| n.is_finite())
                    .map(|n| n.clamp(-1e6, 1e6))
                    .collect();
                if let [x, y, dx, dy] = v[..] {
                    let params = serde_json::json!({
                        "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy,
                    });
                    s.devtools_call_in(browser, "Input.dispatchMouseEvent", params, |_s, r| {
                        if let Err(e) = r {
                            tracing::warn!("PDF scroll: Input.dispatchMouseEvent: {e}");
                        }
                    });
                }
                return;
            }
            // A caret key found no `caret.js` (a new document): the next one brings it.
            if signal == "caret-lost" {
                s.caret_installed = false;
                return;
            }
            let mode = s.core.modeman.mode;
            let cfg = &s.core.config;
            match signal {
                "focus:click"
                    if mode == KeyMode::Normal && cfg.get_bool("input.insert_mode.auto_enter") =>
                {
                    s.core
                        .modeman
                        .enter(KeyMode::Insert, "clicked editable element", true);
                }
                "focus:load" | "focus:auto"
                    if mode == KeyMode::Normal && cfg.get_bool("input.insert_mode.auto_load") =>
                {
                    s.core.modeman.enter(
                        KeyMode::Insert,
                        "editable element focused after load",
                        true,
                    );
                }
                "blur"
                    if mode == KeyMode::Insert && cfg.get_bool("input.insert_mode.auto_leave") =>
                {
                    let _ =
                        s.core
                            .modeman
                            .leave(KeyMode::Insert, "editable element lost focus", true);
                }
                _ => return,
            }
            s.process_mode_events();
            s.sync_chrome();
            s.request_redraw();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64() {
        assert_eq!(base64_decode("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(
            base64_decode("aGVsbG8gd29ybGQ="),
            Some(b"hello world".to_vec())
        );
        assert_eq!(
            base64_decode("iVBORw0K\nGgo="),
            Some(vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
        );
        assert_eq!(base64_decode("!!"), None);
        assert_eq!(mark_url("https://a/b#c"), "https://a/b");
    }
}
