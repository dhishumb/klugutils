//! Page scripts and request blocking in the shell: the fingerprinting protection
//! (`farble.js`, `content.fingerprinting`), the greasemonkey bundle and
//! `content.user_stylesheets` installed per tab through DevTools
//! (`Page.addScriptToEvaluateOnNewDocument`; in cross-site frames through their own
//! sessions, `frames.rs`), `:greasemonkey-reload`, the blocking
//! configuration pushed into `crate::blocking`, and `:adblock-update`.

use super::*;
use crate::blocking;
use ermine_core::fingerprint::{self, Plan};
use std::sync::{Arc, Mutex, OnceLock};

/// `farble.js` without its comments and indentation (a third of its size), so every
/// document parses less. The configuration goes where `/*CONFIG*/ null` stands.
fn farble_template() -> &'static str {
    static JS: OnceLock<String> = OnceLock::new();
    JS.get_or_init(|| {
        include_str!("../js/farble.js")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// `farble.js` with its configuration.
pub(super) fn farble_source(plan: &Plan, key: [u32; 4]) -> String {
    farble_template().replacen("/*CONFIG*/ null", &plan.script_config(key), 1)
}

/// A script for every new document of a tab.
pub(super) struct PageScript {
    source: String,
    /// Also run in the document already there (`runImmediately`).
    now: bool,
    /// In Ermine's world (`world.rs`), not the page's.
    ermine: bool,
}

impl PageScript {
    fn page(source: String, now: bool) -> PageScript {
        PageScript {
            source,
            now,
            ermine: false,
        }
    }

    fn ermine(source: String) -> PageScript {
        PageScript {
            source,
            now: true,
            ermine: true,
        }
    }
}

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

    /// `ermine://security`'s fingerprinting section: the levels and every open page's.
    pub(super) fn fingerprint_section(&self) -> String {
        use super::pages::esc;
        let now = Plan::from_config(&self.core.config);
        let mut body = format!(
            "<h2>Fingerprinting</h2><p class=\"desc\"><code>content.fingerprinting</code> is \
             <b>{}</b>{} (<a href=\"ermine://help/config#fingerprinting\">docs</a>). Pages \
             read canvas, WebGL and audio data with a little noise, and fewer details of the \
             hardware, the same for one site during this run and different for every other \
             site and run. A page's frames follow it. A change applies to pages loaded after \
             it.</p>",
            now.default.name(),
            match now.rules.len() {
                0 => String::new(),
                1 => ", one site pattern".to_string(),
                n => format!(", {n} site patterns"),
            }
        );
        body.push_str("<table><tr><th>Page</th><th>Level</th></tr>");
        let windows = std::iter::once(&self.tabs).chain(self.others.iter().map(|w| &w.tabs));
        for tabs in windows {
            for tab in tabs {
                for p in tab.panes() {
                    let private = p.private.is_some();
                    let level = if p.browser.is_none() {
                        "not loaded".to_string()
                    } else {
                        fingerprint::applied(p.fp_doc.as_ref(), &now, &p.url)
                    };
                    let title = if p.title.is_empty() { &p.url } else { &p.title };
                    body.push_str(&format!(
                        "<tr><td>{}{}<br><span class=\"desc\">{}</span></td><td>{}</td></tr>",
                        esc(title),
                        if private { " (private)" } else { "" },
                        esc(&p.url),
                        esc(&level)
                    ));
                }
            }
        }
        body.push_str("</table>");
        body
    }

    /// The fingerprinting key of pane `tab_id`: the run's, or its private tab's own.
    fn fp_key(&self, tab_id: i32) -> [u32; 4] {
        self.pane_by_id(tab_id)
            .and_then(|p| p.private.as_ref())
            .map_or(self.fp_key, |p| p.fp_key)
    }

    /// The scripts every new document in a tab gets, in order, and the fingerprinting
    /// levels (None: no `farble.js`, every page is off). `farble.js` goes first, so it
    /// runs before the page's scripts and the user's, and only in new documents: run again
    /// in one (a reinstall), its noise would be applied twice and cancel out. The clipboard
    /// guard also runs in new documents only: it wraps the page's functions, and a page
    /// must not be able to tell it is there (no global says it ran already).
    fn page_script_sources(&mut self, tab_id: i32) -> (Vec<PageScript>, Option<Plan>) {
        let plan = Plan::from_config(&self.core.config);
        let plan = plan.any_on().then_some(plan);
        let mut out = Vec::new();
        if let Some(plan) = &plan {
            let key = self.fp_key(tab_id);
            out.push(PageScript::page(farble_source(plan, key), false));
        }
        if self.safety.scripts.1 {
            let js = world::keyed(super::safety::CLIP_JS, world::Source::Main);
            out.push(PageScript::page(js, false));
        }
        // Ermine's world: the insert-mode signals, the login watch (`passwords.js`) and the
        // sign-in check as one source (one DevTools call per document, not three).
        let mut own = format!(
            "{}\n{}",
            super::marks::INSERT_JS,
            super::passwords::page_js()
        );
        if self.safety.scripts.0 {
            own.push('\n');
            own.push_str(super::safety::SIGNIN_JS);
        }
        out.push(PageScript::ermine(world::keyed(&own, world::Source::World)));
        if let Some(css) = &self.user_css {
            // A new document has no element yet when this runs: the style goes in once the
            // parser made `<html>`. Run again (a reinstall), it replaces the text of the
            // element it added (kept in Ermine's world, so the page cannot find it by name).
            out.push(PageScript::ermine(format!(
                "(function(){{var css={};function add(){{\
                 var s=window.__ermine_css;if(s&&s.isConnected){{s.textContent=css;return true;}}\
                 var r=document.head||document.documentElement;if(!r)return false;\
                 s=document.createElement('style');s.textContent=css;\
                 r.appendChild(s);window.__ermine_css=s;return true;}}\
                 if(!add()){{var o=new MutationObserver(function(){{if(add())o.disconnect();}});\
                 o.observe(document,{{childList:true}});}}}})();",
                serde_json::to_string(css).unwrap_or_default()
            )));
        }
        if let Some(gm) = &self.greasemonkey {
            out.push(PageScript::page(gm.clone(), true));
        }
        (out, plan)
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
        let (sources, plan) = self.page_script_sources(tab_id);
        if session.is_none()
            && let Some(pane) = self.pane_mut(tab_id)
        {
            pane.fp_next = plan;
        }
        // Scripts for *new* documents are only injected once the Page domain is enabled on
        // the session (`runImmediately` works without it, future documents do not).
        self.devtools_call(
            tab_id,
            session,
            "Page.enable",
            serde_json::json!({}),
            |_s, _r| {},
        );
        let generation = self.pane_mut(tab_id).map_or(0, |p| p.scripts_gen);
        for script in sources {
            let owner = session.map(str::to_string);
            let mut params = serde_json::json!({
                "source": script.source, "runImmediately": script.now,
            });
            if script.ermine {
                params["worldName"] = world::WORLD.into();
            }
            self.devtools_call(
                tab_id,
                session,
                "Page.addScriptToEvaluateOnNewDocument",
                params,
                move |s, result| match result {
                    Ok(v) => {
                        let Some(id) = v.get("identifier").and_then(|i| i.as_str()) else {
                            return;
                        };
                        if s.pane_mut(tab_id)
                            .is_some_and(|p| p.scripts_gen != generation)
                        {
                            // A reinstall took the identifiers before this one came: its
                            // script would run beside the new one, and its id be kept for good.
                            let id = id.to_string();
                            return s.remove_scripts_in(tab_id, owner.as_deref(), vec![id]);
                        }
                        let Some(pane) = s.pane_mut(tab_id) else {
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
                .map(|t| {
                    t.scripts_gen = t.scripts_gen.wrapping_add(1);
                    std::mem::take(&mut t.page_scripts)
                })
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
        let plan = Some(Plan::from_config(&self.core.config));
        if css != self.user_css || scripts != self.safety.scripts || plan != self.fp_plan {
            self.user_css = css;
            self.safety.scripts = scripts;
            self.fp_plan = plan;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The script's site rule against the public-suffix list (the adblock engine's): the
    /// hosts that matter agree.
    #[test]
    fn sites_agree_with_the_public_suffix_list() {
        for host in [
            "example.com",
            "a.example.com",
            "www.google.com",
            "mail.google.co.uk",
            "news.bbc.co.uk",
            "www.abc.net.au",
            "www.amazon.co.jp",
            "www.mext.go.jp",
            "www.gov.uk",
            "login.microsoftonline.com",
            "teams.microsoft.com",
            "contoso.sharepoint.com",
            "www.example.de",
            "en.wikipedia.org",
            "alice.github.io",
            "docs.alice.github.io",
            "my-app.herokuapp.com",
            "site.netlify.app",
            "app.vercel.app",
            "x.pages.dev",
            "bucket.s3.amazonaws.com",
            "foo.blogspot.com",
            "abc.cloudfront.net",
            "www.example.com.br",
            "www.example.co.in",
            "www.example.co.za",
            "www.example.com.mx",
            "127.0.0.1",
            "localhost",
        ] {
            assert_eq!(
                fingerprint::site(host),
                crate::cookies::site_of(host),
                "{host}"
            );
        }
    }

    #[test]
    fn farble_source_is_configured_and_compact() {
        let plan = Plan::from_config(&Config::new());
        let src = farble_source(&plan, [1, 2, 3, 4]);
        assert!(src.starts_with("(function (C) {"), "{}", &src[..40]);
        assert!(src.ends_with(&format!("}})({});", plan.script_config([1, 2, 3, 4]))));
        assert!(!src.contains("/*CONFIG*/"));
        assert!(
            !src.lines()
                .any(|l| l.starts_with("//") || l.starts_with(' '))
        );
        assert!(src.len() < 16 * 1024, "{} bytes", src.len());
    }
}
