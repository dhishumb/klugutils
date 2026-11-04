//! Page scripts and request blocking in the shell: the greasemonkey bundle and
//! `content.user_stylesheets` installed per tab through DevTools
//! (`Page.addScriptToEvaluateOnNewDocument`; in cross-site frames through their own
//! sessions, `frames.rs`), `:greasemonkey-reload`, the blocking
//! configuration pushed into `crate::blocking`, and `:adblock-update`.

use super::*;
use crate::blocking;
use std::sync::{Arc, Mutex};

impl Shell {
    /// Read the greasemonkey directories and rebuild the bundle.
    pub(super) fn load_greasemonkey(&mut self, quiet: bool) {
        let (scripts, warnings) = crate::greasemonkey::load_all();
        for w in warnings {
            self.error(format!("greasemonkey: {w}"));
        }
        self.greasemonkey = if scripts.is_empty() {
            None
        } else {
            Some(crate::greasemonkey::bundle(&scripts, crate::VERSION))
        };
        if !quiet {
            self.info(format!(
                "Loaded {} greasemonkey script{}.",
                scripts.len(),
                if scripts.len() == 1 { "" } else { "s" }
            ));
        } else if !scripts.is_empty() {
            tracing::info!(
                "greasemonkey: {} script(s): {}",
                scripts.len(),
                scripts
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }

    /// `content.user_stylesheets`: file paths (or one path) whose CSS is injected everywhere.
    fn user_stylesheet_css(&mut self) -> Option<String> {
        let paths: Vec<String> = match self.core.config.get("content.user_stylesheets") {
            Value::Str(s) if !s.is_empty() => vec![s],
            Value::List(items) => items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        };
        let mut css = String::new();
        for p in paths {
            let path = crate::process::expand_user(&p);
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    css.push_str(&text);
                    css.push('\n');
                }
                Err(e) => self.error(format!("content.user_stylesheets: {path}: {e}")),
            }
        }
        (!css.is_empty()).then_some(css)
    }

    /// The scripts every new document in a tab gets, in order.
    fn page_script_sources(&self) -> Vec<String> {
        let mut out = vec![super::marks::INSERT_JS.to_string()];
        // The safety checks as one source: one DevTools call per tab, not two.
        let safety: Vec<&str> = [
            (self.safety.scripts.0, super::safety::SIGNIN_JS),
            (self.safety.scripts.1, super::safety::CLIP_JS),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, js)| *js)
        .collect();
        if !safety.is_empty() {
            out.push(safety.join("\n"));
        }
        if let Some(css) = &self.user_css {
            // A new document has no element yet when this runs: the style goes in once the
            // parser made `<html>`. Run again (a reinstall), it replaces the text.
            out.push(format!(
                "(function(){{var css={};function add(){{\
                 var s=document.getElementById('ermine-user-css');if(s){{s.textContent=css;return true;}}\
                 var r=document.head||document.documentElement;if(!r)return false;\
                 s=document.createElement('style');s.id='ermine-user-css';s.textContent=css;\
                 r.appendChild(s);return true;}}\
                 if(!add()){{var o=new MutationObserver(function(){{if(add())o.disconnect();}});\
                 o.observe(document,{{childList:true}});}}}})();",
                serde_json::to_string(css).unwrap_or_default()
            ));
        }
        if let Some(gm) = &self.greasemonkey {
            out.push(gm.clone());
        }
        out
    }

    /// Install the page scripts in `tab_id` (a new pane's browser) and have its cross-site
    /// frames attached as they appear (`frames.rs`), each getting them too.
    pub(super) fn install_page_scripts(&mut self, tab_id: i32) {
        self.install_scripts_in(tab_id, None);
        self.auto_attach_frames(tab_id, None);
    }

    /// Install the page scripts in `tab_id`'s DevTools session `session` (None: the
    /// tab's own, which covers the main frame and the frames in its process; Some: a
    /// cross-site frame's) and note their identifiers.
    pub(super) fn install_scripts_in(&mut self, tab_id: i32, session: Option<&str>) {
        let sources = self.page_script_sources();
        // Scripts for *new* documents are only injected once the Page domain is enabled on
        // the session (`runImmediately` works without it, future documents do not).
        self.devtools_call(
            tab_id,
            session,
            "Page.enable",
            serde_json::json!({}),
            |_s, _r| {},
        );
        for source in sources {
            let owner = session.map(str::to_string);
            self.devtools_call(
                tab_id,
                session,
                "Page.addScriptToEvaluateOnNewDocument",
                serde_json::json!({"source": source, "runImmediately": true}),
                move |s, result| match result {
                    Ok(v) => {
                        let (Some(id), Some(pane)) = (
                            v.get("identifier").and_then(|i| i.as_str()),
                            s.pane_mut(tab_id),
                        ) else {
                            return;
                        };
                        match &owner {
                            None => pane.page_scripts.push(id.to_string()),
                            Some(o) => {
                                if let Some(f) = pane.frames.iter_mut().find(|f| &f.session == o) {
                                    f.scripts.push(id.to_string());
                                }
                            }
                        }
                    }
                    Err(e) => tracing::warn!("page script install in tab {tab_id}: {e}"),
                },
            );
        }
    }

    /// Replace the page scripts in every tab and in its cross-site frames (takes effect on
    /// the next document load).
    fn reinstall_page_scripts(&mut self) {
        let ids: Vec<i32> = self
            .tabs
            .iter()
            .flat_map(|t| t.panes().iter().map(|p| p.id))
            .collect();
        for id in ids {
            let old = self
                .pane_mut(id)
                .map(|t| std::mem::take(&mut t.page_scripts))
                .unwrap_or_default();
            self.remove_scripts_in(id, None, old);
            for session in self.frame_sessions(id) {
                let old = self
                    .pane_mut(id)
                    .and_then(|p| p.frames.iter_mut().find(|f| f.session == session))
                    .map(|f| std::mem::take(&mut f.scripts))
                    .unwrap_or_default();
                self.remove_scripts_in(id, Some(&session), old);
                self.install_scripts_in(id, Some(&session));
            }
            self.install_scripts_in(id, None);
        }
    }

    fn remove_scripts_in(&mut self, id: i32, session: Option<&str>, identifiers: Vec<String>) {
        for identifier in identifiers {
            self.devtools_call(
                id,
                session,
                "Page.removeScriptToEvaluateOnNewDocument",
                serde_json::json!({"identifier": identifier}),
                |_s, _r| {},
            );
        }
    }

    pub(super) fn cmd_greasemonkey_reload(&mut self, quiet: bool) {
        self.load_greasemonkey(quiet);
        self.reinstall_page_scripts();
    }

    /// Push `content.blocking.*` into the IO-thread state and refresh the user CSS.
    pub(super) fn sync_blocking_config(&mut self) {
        let cfg = &self.core.config;
        let whitelist = cfg
            .get_str_list("content.blocking.whitelist")
            .iter()
            .filter_map(|p| match UrlPattern::parse(p) {
                Ok(p) => Some(p),
                Err(e) => {
                    tracing::warn!("content.blocking.whitelist: {p}: {e}");
                    None
                }
            })
            .collect();
        blocking::configure(blocking::Config {
            enabled: cfg.get_bool("content.blocking.enabled"),
            method: Some(blocking::Method::parse(
                &cfg.get_string("content.blocking.method"),
            )),
            block_subdomains: cfg.get_bool("content.blocking.hosts.block_subdomains"),
            whitelist,
        });
        let css = self.user_stylesheet_css();
        let scripts = self.safety_scripts_wanted();
        if css != self.user_css || scripts != self.safety.scripts {
            self.user_css = css;
            self.safety.scripts = scripts;
            if self.cef_ready {
                self.reinstall_page_scripts();
            }
        }
        self.safety_config_changed();
    }

    /// After the cached lists were read at startup.
    pub(super) fn blocking_loaded(&mut self, result: Result<(usize, bool), String>) {
        match result {
            Ok((hosts, engine)) => {
                tracing::info!(hosts, engine, "block lists loaded from cache");
                if self.core.config.get_bool("content.blocking.enabled") && hosts == 0 && !engine {
                    self.info("Run :adblock-update to get block lists.".into());
                }
            }
            Err(e) => self.error(format!("adblock: {e}")),
        }
    }

    /// `:adblock-update`: fetch every list through Chromium, then rebuild on a worker.
    pub(super) fn cmd_adblock_update(&mut self) {
        let method =
            blocking::Method::parse(&self.core.config.get_string("content.blocking.method"));
        let host_lists = if matches!(method, blocking::Method::Hosts | blocking::Method::Both) {
            self.core
                .config
                .get_str_list("content.blocking.hosts.lists")
        } else {
            Vec::new()
        };
        let adblock_lists = if matches!(method, blocking::Method::Adblock | blocking::Method::Both)
        {
            self.core
                .config
                .get_str_list("content.blocking.adblock.lists")
        } else {
            Vec::new()
        };
        let total = host_lists.len() + adblock_lists.len();
        // The phishing and malware lists (`content.safety.lists`) update with these.
        let safety = !self
            .core
            .config
            .get_str_list("content.safety.lists")
            .is_empty();
        if safety {
            self.safety_update(false);
        }
        if total == 0 {
            if !safety {
                self.error("adblock: no lists configured".into());
            }
            return;
        }
        self.info(format!(
            "adblock: downloading {total} list{}...",
            if total == 1 { "" } else { "s" }
        ));
        let update: blocking::SharedUpdate = Arc::new(Mutex::new(blocking::Update {
            host_texts: Vec::new(),
            adblock_texts: Vec::new(),
            errors: Vec::new(),
            remaining: total,
        }));
        for (url, is_host) in host_lists
            .iter()
            .map(|u| (u.clone(), true))
            .chain(adblock_lists.iter().map(|u| (u.clone(), false)))
        {
            let update = update.clone();
            let url_for_err = url.clone();
            crate::fetch::fetch(
                &url,
                Box::new(move |result| {
                    let finished = {
                        let mut u = update.lock().unwrap();
                        match result {
                            Ok(bytes) => {
                                let text = String::from_utf8_lossy(&bytes).into_owned();
                                if is_host {
                                    u.host_texts.push(text)
                                } else {
                                    u.adblock_texts.push(text)
                                }
                            }
                            Err(e) => u.errors.push(format!("{url_for_err}: {e}")),
                        }
                        u.remaining -= 1;
                        u.remaining == 0
                    };
                    if finished {
                        let u = std::mem::replace(
                            &mut *update.lock().unwrap(),
                            blocking::Update {
                                host_texts: Vec::new(),
                                adblock_texts: Vec::new(),
                                errors: Vec::new(),
                                remaining: 0,
                            },
                        );
                        call_on_main(move |s| s.adblock_lists_fetched(u));
                    }
                }),
            );
        }
    }

    fn adblock_lists_fetched(&mut self, u: blocking::Update) {
        for e in &u.errors {
            self.error(format!("adblock: {e}"));
        }
        if u.host_texts.is_empty() && u.adblock_texts.is_empty() {
            return self.error("adblock: no list could be downloaded".into());
        }
        let host_sources = u.host_texts.len();
        blocking::rebuild(u.host_texts, u.adblock_texts, move |result| {
            call_on_main(move |s| match result {
                Ok((hosts, lists)) => {
                    if host_sources > 0 {
                        s.info(format!(
                            "adblock: Read {hosts} hosts from {host_sources} sources."
                        ));
                    }
                    if lists > 0 {
                        s.info(format!(
                            "adblock: Built the adblock engine from {lists} lists."
                        ));
                    }
                }
                Err(e) => s.error(format!("adblock: {e}")),
            });
        });
    }
}
