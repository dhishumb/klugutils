//! Moving through pages and tabs the way qutebrowser does: `navigate` (prev/next links
//! found by `js/prevnext.js`, `up`, `strip`, `increment`/`decrement` by
//! `url.incdec_segments`), `back`/`forward` into a new tab or window (`-t`/`-b`/`-w`, from
//! the tab's navigation entries), and the per-window tab focus stack behind
//! `tab-focus stack-prev`/`stack-next` (`ermine_core::focusstack`, `tabs.focus_stack_size`).

use super::*;
use std::sync::Mutex;

const PREVNEXT_JS: &str = include_str!("../js/prevnext.js");

/// Where `navigate`, `back` and `forward` open their target.
#[derive(Clone, Copy)]
pub(super) struct Target {
    pub tab: bool,
    pub bg: bool,
    pub window: bool,
}

impl Target {
    pub(super) fn of(args: &ermine_core::command::ParsedArgs) -> Self {
        Self {
            tab: args.flag("tab"),
            bg: args.flag("bg"),
            window: args.flag("window"),
        }
    }

    fn here(self) -> bool {
        !self.tab && !self.bg && !self.window
    }
}

wrap_navigation_entry_visitor! {
    struct EntryCollector {
        entries: Arc<Mutex<Vec<(String, bool)>>>,
    }

    impl NavigationEntryVisitor {
        fn visit(
            &self,
            entry: Option<&mut NavigationEntry>,
            current: ::std::os::raw::c_int,
            _index: ::std::os::raw::c_int,
            _total: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            if let (Some(e), Ok(mut v)) = (entry, self.entries.lock()) {
                v.push((userfree(&e.url()), current != 0));
            }
            1
        }
    }
}

impl Shell {
    /// Open `url` per `target`: here, in a new (background) tab next to this one, or in a
    /// new window.
    fn open_target(&mut self, url: &str, target: Target) {
        // What a private page leads to stays private, in its context.
        let private = self.cur_private();
        if target.window {
            self.open_window_in(vec![SessionTab::single(url)], 0, private);
        } else if target.tab || target.bg {
            let pos = self.new_tab_index(true);
            self.open_tab_in(url, target.bg, pos, private);
        } else {
            self.navigate(url);
        }
    }

    /// `navigate WHERE`: `prev`/`next` links of the page, `up` the path, `strip` the query
    /// and fragment, `increment`/`decrement` the last number in the URL.
    pub(super) fn cmd_navigate(&mut self, what: &str, n: i64, target: Target) {
        match what {
            "prev" | "next" => return self.navigate_prevnext(what == "prev", target),
            "up" | "strip" | "increment" | "decrement" => {}
            other => return self.error(format!("navigate: Invalid value {other}")),
        }
        let Ok(mut u) = url::Url::parse(&self.state.url) else {
            return self.error("Current URL is invalid!".into());
        };
        let url = match what {
            "up" => {
                let mut segments: Vec<String> = u
                    .path_segments()
                    .map(|s| s.map(str::to_string).collect())
                    .unwrap_or_default();
                for _ in 0..n {
                    if segments.last().is_some_and(|s| s.is_empty()) {
                        segments.pop();
                    }
                    segments.pop();
                }
                u.set_query(None);
                u.set_fragment(None);
                let path = if segments.is_empty() {
                    "/".to_string()
                } else {
                    format!("/{}/", segments.join("/"))
                };
                u.set_path(&path);
                u.to_string()
            }
            "strip" => {
                u.set_query(None);
                u.set_fragment(None);
                u.to_string()
            }
            _ => {
                let segments = self.core.config.get_str_list("url.incdec_segments");
                match ermine_core::navigate::incdec(u.as_str(), what == "increment", n, &segments) {
                    Ok(url) => url,
                    Err(e) => return self.error(e),
                }
            }
        };
        self.open_target(&url, target);
    }

    /// `navigate prev`/`next` (`[[`/`]]`): the page's rel=prev/next link, or the first
    /// link whose text matches `hints.prev_regexes`/`hints.next_regexes`.
    fn navigate_prevnext(&mut self, prev: bool, target: Target) {
        let regexes = self.core.config.get_str_list(if prev {
            "hints.prev_regexes"
        } else {
            "hints.next_regexes"
        });
        let code = format!(
            "{PREVNEXT_JS}({prev}, {})",
            serde_json::Value::from(regexes)
        );
        self.eval_js_result(&code, move |s, result| match result {
            Ok(serde_json::Value::String(url)) if !url.is_empty() => {
                tracing::debug!(url, prev, "navigate prev/next");
                s.open_target(&url, target)
            }
            Ok(_) => s.error(format!(
                "No {} links found!",
                if prev { "prev" } else { "forward" }
            )),
            Err(e) => s.error(format!("navigate: {e}")),
        });
    }

    /// `back`/`forward`: in this tab through the page's history; with `-t`/`-b`/`-w` the
    /// entry `n` steps away opens in a new tab or window and this one stays.
    pub(super) fn cmd_history(&mut self, back: bool, n: i64, target: Target) {
        if target.here() {
            let n = if back { -n } else { n };
            return self.eval_js(&format!("history.go({n})"));
        }
        let Some(host) = self.host() else {
            return;
        };
        let entries = Arc::new(Mutex::new(Vec::new()));
        let mut visitor = EntryCollector::new(entries.clone());
        // Synchronous on the UI thread: the visitor has run when this returns.
        host.navigation_entries(Some(&mut visitor), 0);
        let entries = std::mem::take(&mut *entries.lock().unwrap());
        let Some(cur) = entries.iter().position(|(_, c)| *c) else {
            return self.error("No history for this tab".into());
        };
        let want = if back {
            cur.checked_sub(n.max(1) as usize)
        } else {
            Some(cur + n.max(1) as usize).filter(|&i| i < entries.len())
        };
        match want {
            Some(i) => {
                let url = entries[i].0.clone();
                self.open_target(&url, target);
            }
            None if back => self.error("At beginning of history.".into()),
            None => self.error("At end of history.".into()),
        }
    }

    /// The focus is about to leave the current tab for another one: remember it for
    /// `tab-focus stack-prev`.
    pub(super) fn push_focus_stack(&mut self) {
        let size = self.core.config.get_int("tabs.focus_stack_size");
        self.focus_stack.set_size(size);
        if let Some(t) = self.tabs.get(self.current) {
            self.focus_stack.on_switch(t.id());
        }
    }

    /// `tab-focus stack-prev` / `stack-next`.
    pub(super) fn tab_focus_stack(&mut self, next: bool) {
        let Some(cur) = self.tabs.get(self.current).map(|t| t.id()) else {
            return;
        };
        let ids: Vec<u64> = self.tabs.iter().map(|t| t.id()).collect();
        let alive = |id: u64| ids.contains(&id);
        let found = if next {
            self.focus_stack.next(cur, alive)
        } else {
            self.focus_stack.prev(cur, alive)
        };
        match found.and_then(|id| ids.iter().position(|&t| t == id)) {
            Some(idx) => self.switch_to(idx),
            None => {
                self.focus_stack.cancel();
                self.error("Could not find requested tab!".into())
            }
        }
    }
}
