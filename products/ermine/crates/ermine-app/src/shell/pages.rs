//! The `ermine://` pages (qutebrowser's `qute://`): rendered from shell state on the main
//! thread for `crate::scheme`. Plain HTML, one shared stylesheet, no scripts except where a
//! page needs one (`back`).

use super::*;
use crate::scheme::Page;

/// HTML-escape text or an attribute value. Every value a page interpolates goes through
/// here (titles, URLs, bookmark and folder names, history, log lines, settings).
pub fn esc(s: &str) -> String {
    ermine_core::markdown::escape(s)
}

/// An `href` attribute for a stored URL (bookmark, quickmark, history entry), or nothing
/// for a `javascript:`/`data:`/`vbscript:` one: followed from an `ermine://` page, it
/// would run with that page's privileges (its action token). Such entries show as text.
fn href_attr(url: &str) -> String {
    if ermine_core::markdown::is_script_url(url) {
        String::new()
    } else {
        format!(" href=\"{}\"", esc(url))
    }
}

const CSS: &str = "body{font-family:sans-serif;margin:2em auto;max-width:72em;padding:0 1em;\
color:#222;background:#fafafa;line-height:1.4;overflow-wrap:anywhere}h1{font-size:1.4em}h2{font-size:1.1em;\
border-bottom:1px solid #ccc;padding-bottom:.2em;margin-top:1.6em}table{border-collapse:collapse;\
width:100%;table-layout:fixed}td,th{padding:.15em .8em .15em 0;vertical-align:top;text-align:left}\
td.k{color:#555;font-family:monospace;width:30%}td.m{font-family:monospace}\
a{color:#1a0dab;text-decoration:none}a:hover{text-decoration:underline}p.empty{color:#888}\
pre{white-space:pre-wrap;background:#fff;border:1px solid #ddd;padding:1em;font-size:.9em}\
tr.changed td{background:#fff6d6}nav a{margin-right:1em}code{background:#eee;padding:0 .2em}\
.desc{color:#555;font-size:.9em}\
.doc table{table-layout:auto;margin:.6em 0}.doc td,.doc th{border-bottom:1px solid #e4e4e4}\
.doc th{color:#555}.doc pre code{background:none;padding:0}.doc blockquote{color:#555;margin-left:1em}\
.search input{width:100%;font-size:1.1em;padding:.5em .8em;border:1px solid #ccc;border-radius:.5em;\
box-sizing:border-box;margin:.5em 0 1em;background:#fff}\
.tiles{display:grid;grid-template-columns:repeat(auto-fill,minmax(9em,1fr));gap:.8em;margin:.6em 0 1.4em}\
.tile{display:flex;flex-direction:column;align-items:center;text-align:center;padding:1em .5em .7em;\
background:#fff;border:1px solid #ddd;border-radius:.6em;color:#222;overflow:hidden}\
.tile:hover{border-color:#999;text-decoration:none;box-shadow:0 1px 4px rgba(0,0,0,.12)}\
.tile .icon{position:relative;width:2.6em;height:2.6em;margin-bottom:.5em}\
.tile .ini{position:absolute;inset:0;display:flex;align-items:center;justify-content:center;\
background:#dde3ef;color:#334;border-radius:.5em;font-size:1.3em;font-weight:bold}\
.tile img{position:absolute;inset:0;width:100%;height:100%;padding:.5em;box-sizing:border-box;\
background:#fff;border-radius:.5em}\
.tile .name{font-weight:600;max-width:100%;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}\
.tile .host{color:#777;font-size:.8em;max-width:100%;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}\
.around{margin:.2em 0 1.2em}.around p{margin:.2em 0}\
.around h2{font-size:.95em;color:#555;border:0;margin:0 0 .3em;padding:0}\
.chip{display:inline-block;margin:0 1em .35em 0;font-size:.9em;color:#444;white-space:nowrap}\
kbd{font-family:monospace;font-size:.95em;background:#fff;border:1px solid #ccc;\
border-bottom-width:2px;border-radius:.3em;padding:0 .35em;color:#222}\
@media (prefers-color-scheme: dark){body{color:#ddd;background:#1b1b1f}a{color:#8ab4f8}td.k{color:#aaa}\
pre{background:#111;border-color:#333}tr.changed td{background:#3a3520}code{background:#2a2a2e}\
h2{border-color:#444}.search input{background:#26262b;color:#eee;border-color:#444}\
.tile{background:#26262b;border-color:#3a3a40;color:#ddd}.tile:hover{border-color:#777}\
.tile .ini{background:#3a4260;color:#dde}.tile .host{color:#999}.desc{color:#aaa}p.empty{color:#888}\
.around h2{color:#aaa}.chip{color:#bbb}kbd{background:#26262b;border-color:#444;color:#eee}}";

/// The pages' colours under a theme with page colours (`ermine_core::themes::page_css`
/// sets the variables): after every other style of the page, so it beats both the light
/// and the dark one.
const THEMED: &str = "body{color:var(--fg);background:var(--bg)}a,.acts a.act:hover{color:var(--accent)}\
h2,.doc td,.doc th,details .fbody,table.tabs td.p{border-color:var(--border)}\
td.k,.desc,.doc th,.doc blockquote,.around h2,.chip,p.empty,.tile .host,table.tabs td.u,\
table.tabs tr.pane td.k,table.bm td.u,.count,.acts a.act{color:var(--muted)}\
pre,code,kbd,.search input,#filter,.tile,.count{background:var(--panel)}\
pre,kbd,.search input,#filter,.tile{border-color:var(--border)}\
.search input,#filter,kbd,.tile{color:var(--fg)}.tile:hover{border-color:var(--accent)}\
.tile .ini{background:color-mix(in srgb,var(--accent) 25%,var(--panel));color:var(--fg)}\
tr.changed td{background:color-mix(in srgb,var(--accent) 15%,var(--bg))}\
p.warn{background:color-mix(in srgb,#e05252 18%,var(--bg));\
border-color:color-mix(in srgb,#e05252 45%,var(--bg))}";

thread_local! {
    /// The active theme's page style (`sync_theme`), the text of every page's
    /// `<style id="ermine-theme">`; empty while the pages keep their own.
    static THEME_STYLE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// The id of the `<style>` element that carries the theme on every page `page` renders.
const THEME_STYLE_ID: &str = "ermine-theme";

/// The config changed: the pages take the colours of the theme `colors.theme` names.
/// True when their style changed, so open pages need `theme_js` (an unrelated setting
/// leaves them alone).
pub(super) fn sync_theme(cfg: &Config) -> bool {
    let style = ermine_core::themes::page_css(cfg)
        .map(|vars| format!("{vars}{THEMED}"))
        .unwrap_or_default();
    THEME_STYLE.with(|s| {
        let mut s = s.borrow_mut();
        let changed = *s != style;
        *s = style;
        changed
    })
}

/// JavaScript that gives an open page the current theme style: it replaces the text of
/// the page's theme element, so the page looks as it would reloaded and keeps its scroll
/// and form state. Documents that are not Ermine's pages (a pane whose URL is out of
/// date, a resource `page` did not render) have no such element and are left alone.
pub(super) fn theme_js() -> String {
    let css = THEME_STYLE.with(|s| s.borrow().clone());
    format!(
        "(function(){{if(!/^(ermine|qute):$/.test(location.protocol))return;\
         var s=document.getElementById({id});if(s)s.textContent={css};}})()",
        id = serde_json::to_string(THEME_STYLE_ID).unwrap_or_default(),
        css = serde_json::to_string(&css).unwrap_or_default(),
    )
}

/// Whether a pane showing `url` shows one of Ermine's pages (which carry the theme).
pub(super) fn is_page_url(url: &str) -> bool {
    url.starts_with("ermine:") || url.starts_with("qute:")
}

/// `(mode, command line)` pairs, one per key of a chip.
type Steps = &'static [(&'static str, &'static str)];

/// The start page's "Getting around" strip: `(word, steps, fallback)`. A step is
/// `(mode, command line)`; the chip shows the key bound to each step, or the fallback
/// command when the first step has no key.
const GETTING_AROUND: &[(&str, Steps, &str)] = &[
    ("back", &[("normal", "back")], ":back"),
    ("forward", &[("normal", "forward")], ":forward"),
    ("open URL", &[("normal", "cmd-set-text -s :open")], ":open"),
    (
        "new tab",
        &[("normal", "cmd-set-text -s :open -t")],
        ":open -t",
    ),
    ("follow a link", &[("normal", "hint")], ":hint"),
    ("find on page", &[("normal", "cmd-set-text /")], ":search"),
    (
        "copy text",
        &[("normal", "mode-enter caret"), ("caret", "yank selection")],
        ":mode-enter caret",
    ),
    ("bookmark", &[("normal", "bookmark-add")], ":bookmark-add"),
    (
        "bookmark into a folder",
        &[("normal", "bookmark-add --ask-folder")],
        ":bookmark-add --ask-folder",
    ),
    (
        "open a bookmark",
        &[("normal", "bookmark-jump")],
        ":bookmark-jump",
    ),
    (
        "bookmarks",
        &[("normal", "bookmark-list")],
        ":bookmark-list",
    ),
    ("every key", &[("normal", "keys")], ":keys"),
    ("help", &[("normal", "help")], ":help"),
];

/// A key as a chip shows it: `<F1>` -> `F1`, `<Ctrl-T>` -> `Ctrl-T`; sequences as they are.
fn key_label(key: &str) -> &str {
    match key.strip_prefix('<').and_then(|k| k.strip_suffix('>')) {
        Some(inner) if !inner.contains(['<', '>']) => inner,
        _ => key,
    }
}

/// The "Getting around" strip: a chip per everyday action with the key bound to it now
/// (`key_for(mode, command)`); an unbound action shows its command instead.
fn getting_around(key_for: impl Fn(&str, &str) -> Option<String>) -> String {
    let mut out = String::from("<div class=\"around\"><h2>Getting around</h2><p>");
    for (word, steps, fallback) in GETTING_AROUND {
        let keys: Vec<String> = steps
            .iter()
            .map_while(|(mode, command)| key_for(mode, command))
            .map(|k| format!("<kbd>{}</kbd>", esc(key_label(&k))))
            .collect();
        let keys = if keys.is_empty() {
            format!("<kbd>{}</kbd>", esc(fallback))
        } else {
            keys.join(" … ")
        };
        out.push_str(&format!("<span class=\"chip\">{keys} {}</span>", esc(word)));
    }
    out.push_str(
        "</p><p class=\"desc\"><kbd>Esc</kbd> leaves a mode, <kbd>:</kbd> opens the command \
         line. <a href=\"ermine://help/cheatsheet\">Cheat sheet</a> · \
         <a href=\"ermine://help/guide\">guide</a> · \
         <a href=\"ermine://bindings\">all bindings</a></p></div>",
    );
    out
}

/// How many top-level bookmarks the start page shows as tiles.
const START_BOOKMARKS: usize = 24;

pub(super) fn page(title: &str, body: &str) -> Page {
    let theme = THEME_STYLE.with(|s| s.borrow().clone());
    let theme = format!("<style id=\"{THEME_STYLE_ID}\">{theme}</style>");
    Page::html(format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title><style>{CSS}</style>\
         </head><body><nav><a href=\"ermine://start\">start</a><a href=\"ermine://bookmarks\">bookmarks</a>\
         <a href=\"ermine://history\">history</a><a href=\"ermine://tabs\">tabs</a>\
         <a href=\"ermine://settings\">settings</a><a href=\"ermine://bindings\">bindings</a>\
         <a href=\"ermine://help\">help</a><a href=\"ermine://sso\">sso</a><a href=\"ermine://version\">version</a>\
         <a href=\"ermine://log\">log</a><a href=\"ermine://themes\">themes</a>\
         <a href=\"ermine://security\">security</a></nav>{body}{theme}\
         </body></html>",
        esc(title)
    ))
}

fn link(url: &str, text: &str) -> String {
    let text = if text.is_empty() { url } else { text };
    format!("<a{}>{}</a>", href_attr(url), esc(text))
}

pub(super) fn time_str(atime: i64) -> String {
    // Local-time formatting without a date crate: UTC days/seconds are enough for a log.
    let days = atime.div_euclid(86400);
    let secs = atime.rem_euclid(86400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        secs / 3600,
        (secs % 3600) / 60
    )
}

impl Shell {
    /// The pages' theme style changed (`Core::page_theme_changed`): every open Ermine page
    /// in every window, private tabs included, takes it without a reload. A discarded pane
    /// has no browser and renders the new style when it loads again.
    pub(super) fn push_page_theme(&mut self) {
        if !std::mem::take(&mut self.core.page_theme_changed) {
            return;
        }
        let js = theme_js();
        self.for_each_window(|s| {
            let frames = s
                .tabs
                .iter()
                .flat_map(|t| t.panes())
                .filter(|p| is_page_url(&p.url))
                .filter_map(|p| p.browser.as_ref()?.main_frame());
            for frame in frames {
                frame.execute_java_script(Some(&CefString::from(js.as_str())), None, 0);
            }
        });
    }

    /// Render `url` (`ermine://path?query#fragment`; `qute://` is accepted too).
    /// `initiator` is the URL of the frame the request came from (page actions check it).
    pub fn render_page(&mut self, url: &str, initiator: &str) -> Page {
        let rest = url
            .strip_prefix("ermine://")
            .or_else(|| url.strip_prefix("qute://"))
            .unwrap_or("");
        let rest = rest.split('#').next().unwrap_or("");
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let path = path.trim_end_matches('/');
        let (head, tail) = path.split_once('/').unwrap_or((path, ""));
        match head {
            "" | "start" => self.page_start(),
            "bookmarks" | "tabs" | "themes" | "passwords" if tail == "do" => {
                self.page_action(head, query, initiator)
            }
            "bookmarks" if tail == "refused" => Page::forbidden(
                "A bookmarks page action was refused: it did not come from ermine://bookmarks \
                 in this run of Ermine.",
            ),
            "bookmarks" => self.page_bookmarks(),
            "tabs" if tail == "refused" => Page::forbidden(
                "A tabs page action was refused: it did not come from ermine://tabs in this \
                 run of Ermine.",
            ),
            "tabs" => self.page_tabs(),
            "themes" if tail == "refused" => Page::forbidden(
                "A themes page action was refused: it did not come from ermine://themes in \
                 this run of Ermine, or it was not `set colors.theme NAME`.",
            ),
            "themes" => self.page_themes(),
            "passwords" if tail == "refused" => Page::forbidden(
                "A passwords page action was refused: it did not come from \
                 ermine://passwords in this run of Ermine.",
            ),
            "passwords" => self.page_passwords(),
            "warning" if tail == "do" => self.warning_action(query, initiator),
            "warning" => self.page_warning(query),
            "security" => self.page_security(),
            "history" => self.page_history(query),
            "version" => self.page_version(),
            "log" => self.page_log(query),
            "plainlog" => Page::text(crate::logbuf::lines().join("\n")),
            "settings" => self.page_settings(),
            "bindings" => self.page_bindings(),
            "configdiff" => self.page_configdiff(),
            "help" => self.page_help(tail),
            "back" => page(
                "Suspended tab",
                "<h1>Tab not loaded</h1><p>This tab was restored lazily. \
                 <a href=\"javascript:history.back()\">Load it</a> or press <code>H</code>.</p>",
            ),
            "spawn-output" => self.page_spawn_output(),
            "sso" => self.page_sso(),
            "retention" => self.page_retention(),
            _ => Page::not_found(url),
        }
    }

    /// The home screen: a search box and shortcut tiles (quickmarks, bookmarks, most
    /// visited sites). Tiles are plain links, so hints (`f`) work on them.
    fn page_start(&self) -> Page {
        let mut body = String::from("<h1>Ermine</h1>");
        let template = self
            .core
            .config
            .get("url.searchengines")
            .get("DEFAULT")
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "https://duckduckgo.com/?q={}".into());
        if let Some(form) = search_form(&template) {
            body.push_str(&form);
        }
        let quickmarks: Vec<(String, String)> = self
            .urlmarks
            .quickmarks
            .iter()
            .map(|(n, u)| (n.to_string(), u.to_string()))
            .collect();
        // Top-level bookmarks only (Chrome's bookmarks bar lands there on import); the
        // folders are one click away on ermine://bookmarks.
        let bookmarks: Vec<(String, String)> = self
            .urlmarks
            .bookmarks
            .iter()
            .filter(|b| b.folder.is_empty())
            .take(START_BOOKMARKS)
            .map(|b| (b.title.clone(), b.url.clone()))
            .collect();
        let top: Vec<(String, String)> = self
            .history
            .top(12)
            .into_iter()
            .map(|e| (e.title, e.url))
            .collect();
        if quickmarks.is_empty() && bookmarks.is_empty() && top.is_empty() {
            body.push_str(
                "<p class=\"empty\">No shortcuts yet. Press <code>m</code> on a page to add a \
                 quickmark or <code>M</code> for a bookmark; sites you visit often appear here \
                 too.</p>",
            );
        }
        body.push_str(&getting_around(|mode, command| {
            self.first_key(mode, command)
        }));
        body.push_str(&tiles("Quickmarks", &quickmarks));
        body.push_str(&tiles("Bookmarks", &bookmarks));
        body.push_str(&tiles("Most visited", &top));
        page("Ermine", &body)
    }

    /// The simplest key bound to exactly `command` in `mode` (the live bindings, so a
    /// rebinding shows): a plain key before a `<...>` one, then the shortest.
    pub(super) fn first_key(&self, mode: &str, command: &str) -> Option<String> {
        self.core
            .modeman
            .config()
            .bindings_for(mode)
            .filter(|(_, c)| c.trim() == command)
            .map(|(k, _)| k.to_string())
            .min_by_key(|k| (k.starts_with('<'), k.chars().count(), k.clone()))
    }

    /// `ermine://sso`: the Entra device sign-in diagnostics.
    fn page_sso(&self) -> Page {
        let mut body = String::from("<h1>Corporate sign-in</h1>");
        let enabled = crate::entra::enabled();
        let authorities = crate::entra::authorities();
        body.push_str("<h2>Entra ID device sign-in</h2>");
        if !crate::entra::supported() {
            body.push_str("<p class=\"desc\">Not available on this platform yet (the Linux broker comes later). \
                Web sign-in works; the device-bound headers do not.</p>");
        }
        body.push_str("<table>");
        body.push_str(&format!(
            "<tr><td class=\"k\">auth.entra.enabled</td><td>{enabled}</td></tr>"
        ));
        for host in &authorities {
            let state = if crate::entra::supported() {
                if crate::entra::can_perform(host) {
                    "SSO extension registered"
                } else {
                    "no SSO extension for this host"
                }
            } else {
                "n/a"
            };
            body.push_str(&format!(
                "<tr><td class=\"k\">{}</td><td>{state}</td></tr>",
                esc(host)
            ));
        }
        body.push_str("</table>");
        body.push_str("<h2>Attempts</h2>");
        let attempts = crate::entra::attempts();
        if attempts.is_empty() {
            body.push_str("<p class=\"empty\">None yet. Open a page that signs in through Microsoft; each navigation to an authority host is listed here.</p>");
        } else {
            body.push_str(&rows(attempts.iter().map(|a| {
                let mut text = format!("{}: {}", esc(&a.host), esc(&a.outcome));
                if !a.headers.is_empty() {
                    text.push_str(&format!(" ({})", esc(&a.headers.join(", "))));
                }
                (time_str(a.when), text)
            })));
        }
        body.push_str(
            "<h2>For IT</h2><p class=\"desc\">The Microsoft Enterprise SSO extension answers only apps on its \
             allowlist. Ermine's bundle id is <code>com.dhishumb.ermine</code>; add it to the extension \
             configuration's <code>AppAllowList</code> (or <code>AppPrefixAllowList</code>) in the MDM profile, \
             or enable <code>Enable_SSO_On_All_ManagedApps</code>. Ermine sends Firefox's request \
             (<code>get_sso_cookies</code>, protocol version 4) and attaches the returned \
             <code>prt_headers</code> and <code>device_headers</code> to navigations to the hosts above.</p>",
        );
        page("Corporate sign-in", &body)
    }

    fn page_bookmarks(&self) -> Page {
        let paths = self.jump_key_paths();
        let mut body = String::from("<h1 id=\"quickmarks\">Quickmarks</h1>");
        body.push_str(&rows_html(self.urlmarks.quickmarks.iter().enumerate().map(
            |(i, (n, u))| {
                let key = paths
                    .quickmarks
                    .get(i)
                    .cloned()
                    .flatten()
                    .unwrap_or_default();
                (format!("{}{}", key_html(&key, false), esc(n)), link(u, u))
            },
        )));
        body.push_str("<h1 id=\"bookmarks\">Bookmarks</h1>");
        let b = &self.urlmarks.bookmarks;
        if let Some(why) = &self.urlmarks.broken {
            body.push_str(&format!(
                "<p class=\"warn\">bookmarks.toml could not be read and is left alone: {}. \
                 Fix it and run <code>:bookmarks-reload</code>.</p>",
                esc(why)
            ));
        }
        let token = &self.urlmarks.token;
        let new_folder = action("cmd-set-text -s :bookmark-folder-new ", token, "new folder");
        let key = |command: &str, fallback: &str| {
            esc(&self
                .first_key("normal", command)
                .unwrap_or_else(|| format!(":{fallback}")))
        };
        let (add, add_folder, jump) = (
            key("bookmark-add", "bookmark-add"),
            key("bookmark-add --ask-folder", "bookmark-add --ask-folder"),
            key("bookmark-jump", "bookmark-jump"),
        );
        if b.is_empty() && b.folders().is_empty() {
            body.push_str(&format!(
                "<p class=\"empty\">None yet. <code>{add}</code> bookmarks the page, \
                 <code>{add_folder}</code> asks for a folder first (type a new name to create \
                 one). <span class=\"acts\">{new_folder}</span></p>",
            ));
            return page("Bookmarks", &body);
        }
        body.push_str(&format!(
            "<input id=\"filter\" type=\"search\" placeholder=\"Filter by title, URL or folder \
             (gi)\" autocomplete=\"off\"><p class=\"desc\">{} bookmarks in {} folders. \
             <code>{add}</code> bookmarks a page, <code>{add_folder}</code> into a folder (on a \
             page already bookmarked it moves it). Here, <b>move</b> asks for a folder \
             (a new name creates it), <b>rename</b> renames or nests a folder \
             (<code>Work/Old</code>), <b>delete</b> on a folder moves its bookmarks up, \
             <b>key</b> sets a bookmark's own key. <span class=\"acts\">{new_folder}</span></p>\
             <p class=\"lead\">To open one, press <kbd>{jump}</kbd> and then the keys \
             before its title (with Shift for a new tab). The keys alone do nothing on \
             this page.</p>",
            b.len(),
            b.folders().len()
        ));
        body.push_str(&bookmark_rows(b, "", token, &paths));
        for f in b.subfolders("") {
            body.push_str(&folder_html(b, f, token, &paths));
        }
        body.push_str(BOOKMARKS_EXTRA);
        page("Bookmarks", &body)
    }

    /// The window's tabs, each with its panes indented under it. Every row is a link
    /// that focuses that tab (or that pane and its tab) through `ermine://tabs/do`, so
    /// hints (`f`) reach them.
    fn page_tabs(&self) -> Page {
        let token = &self.urlmarks.token;
        let mut body = String::from(
            "<h1>Tabs</h1><p class=\"desc\">Follow a tab or a pane to focus it \
             (<code>:tab-select N</code>, <code>:tab-select N.M</code>).</p><table class=\"tabs\">",
        );
        for (i, t) in self.tabs.iter().enumerate() {
            let p = t.focused_pane();
            let title = t.name().or(p.name.as_deref()).unwrap_or(&p.title);
            let title = if title.is_empty() { &p.url } else { title };
            let mut notes = Vec::new();
            if i == self.current {
                notes.push("current".to_string());
            }
            if t.len() > 1 {
                notes.push(format!("{} panes, {}", t.len(), t.layout().name()));
            }
            if t.pinned() {
                notes.push("pinned".into());
            }
            if t.panes().iter().all(|p| p.browser.is_none()) {
                notes.push("discarded".into());
            }
            let notes = if notes.is_empty() {
                String::new()
            } else {
                format!(" <span class=\"count\">{}</span>", esc(&notes.join(", ")))
            };
            body.push_str(&format!(
                "<tr class=\"tab\"><td class=\"k\">{}</td><td>{}{notes}</td><td class=\"u\">{}</td></tr>",
                i + 1,
                action_on("tabs", &format!("tab-select {}", i + 1), token, &esc(title)),
                esc(&p.url),
            ));
            if t.len() < 2 {
                continue;
            }
            for (j, pane) in t.panes().iter().enumerate() {
                let title = pane.name.as_deref().unwrap_or(&pane.title);
                let title = if title.is_empty() { &pane.url } else { title };
                let focused = match (j == t.focused(), pane.browser.is_none()) {
                    (true, false) => " <span class=\"count\">focused</span>",
                    (true, true) => " <span class=\"count\">focused, discarded</span>",
                    (false, true) => " <span class=\"count\">discarded</span>",
                    (false, false) => "",
                };
                body.push_str(&format!(
                    "<tr class=\"pane\"><td class=\"k\">{}.{}</td><td class=\"p\">{}{focused}</td>\
                     <td class=\"u\">{}</td></tr>",
                    i + 1,
                    j + 1,
                    action_on(
                        "tabs",
                        &format!("tab-select {}.{}", i + 1, j + 1),
                        token,
                        &esc(title)
                    ),
                    esc(&pane.url),
                ));
            }
        }
        body.push_str("</table>");
        if self.tabs.is_empty() {
            body = "<h1>Tabs</h1><p class=\"empty\">None yet.</p>".into();
        }
        body.push_str(TABS_EXTRA);
        page("Tabs", &body)
    }

    /// The theme switcher: one link per theme with a strip of its colours, the current one
    /// marked. A link runs `set colors.theme NAME` through `ermine://themes/do`.
    fn page_themes(&self) -> Page {
        use ermine_core::themes::{self, THEMES};
        let token = &self.urlmarks.token;
        let active = themes::active(&self.core.config).name;
        let mut body = String::from(
            "<h1>Themes</h1><p class=\"desc\">A theme colours the tab bar, the status bar, \
             the completion, prompts, messages, hint labels and these pages. Click one to use \
             it, or <code>:set colors.theme NAME</code>; it applies at once and is saved in \
             <code>autoconfig.toml</code>. A <code>colors.*</code> setting you set yourself (in \
             <code>config.toml</code> or with <code>:set</code>) overrides the theme for that \
             colour.</p><div class=\"themes\">",
        );
        for t in THEMES {
            let current = t.name == active;
            let inner = format!(
                "<span class=\"tname\">{}{}</span><span class=\"desc\">{} \
                 &middot; <code>{}</code></span>{}",
                esc(t.label),
                if current {
                    " <span class=\"count\">current</span>"
                } else {
                    ""
                },
                esc(t.about),
                esc(t.name),
                swatches(t),
            );
            let link = action_on(
                "themes",
                &format!("set colors.theme {}", t.name),
                token,
                &inner,
            );
            body.push_str(&if current {
                link.replacen("class=\"act\"", "class=\"act cur\"", 1)
            } else {
                link
            });
        }
        body.push_str("</div>");
        let customized: Vec<&str> = themes::CHROME_KEYS
            .iter()
            .copied()
            .filter(|k| self.core.config.user_value(k).is_some())
            .collect();
        if !customized.is_empty() {
            body.push_str(&format!(
                "<p class=\"desc\">Set by you, so no theme changes them: {}.</p>",
                customized
                    .iter()
                    .map(|k| format!("<code>{}</code>", esc(k)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        body.push_str(THEMES_EXTRA);
        page("Themes", &body)
    }

    fn page_history(&self, query: &str) -> Page {
        let limit = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("limit="))
            .and_then(|v| v.parse().ok())
            .unwrap_or(1000usize);
        let entries = self.history.recent(limit);
        let mut body = format!(
            "<h1>History</h1><p class=\"desc\">{} most recent entries. \
             <a href=\"ermine://history?limit=10000\">Show more</a></p>",
            entries.len()
        );
        if self.history.has_older() {
            body.push_str(
                "<p class=\"desc\">Older pages are kept on disk, not in memory: \
                 <code>:open</code> still completes them.</p>",
            );
        }
        if let Err(e) = crate::store::key() {
            body.push_str(&format!(
                "<p class=\"desc\">History is off: {}</p>",
                esc(&e)
            ));
        }
        body.push_str(&rows(
            entries
                .iter()
                .map(|e| (time_str(e.atime), link(&e.url, &e.title))),
        ));
        page("History", &body)
    }

    fn page_version(&self) -> Page {
        let dir = crate::ermine_dir();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let age = crate::days_since(crate::CEF_BUILD_DATE, now);
        let hardening = crate::hardening::check();
        let mut cef_date = crate::CEF_BUILD_DATE.to_string();
        if let Some(days) = age {
            cef_date.push_str(&format!(" ({days} days ago)"));
        }
        // Chromium ships security fixes about weekly; a CEF this old has missed several.
        if age.is_some_and(|d| d > 30) {
            cef_date.push_str(
                "</td></tr><tr><td class=\"k\">warning</td><td>This CEF build is more than \
                 30 days old and lacks Chromium's newer security fixes: update Ermine.",
            );
        }
        let body = format!(
            "<h1>Version</h1><table>\
             <tr><td class=\"k\">ermine</td><td>{}</td></tr>\
             <tr><td class=\"k\">chromium</td><td>{}</td></tr>\
             <tr><td class=\"k\">chrome stable</td><td>{}</td></tr>\
             <tr><td class=\"k\">cef</td><td>{}</td></tr>\
             <tr><td class=\"k\">cef build date</td><td>{cef_date}</td></tr>\
             <tr><td class=\"k\">sandbox</td><td>{}</td></tr>\
             <tr><td class=\"k\">site isolation</td><td>{}</td></tr>\
             <tr><td class=\"k\">platform</td><td>{} {}</td></tr>\
             <tr><td class=\"k\">home</td><td class=\"m\">{}</td></tr>\
             <tr><td class=\"k\">config</td><td class=\"m\">{}</td></tr>\
             <tr><td class=\"k\">profile</td><td class=\"m\">{}</td></tr>\
             <tr><td class=\"k\">store</td><td class=\"m\">{}</td></tr>\
             <tr><td class=\"k\">user agent</td><td class=\"m\">{}</td></tr>\
             </table><h2>Counters</h2><p class=\"desc\">Sizes of the browser's long-lived \
             state, for finding leaks: after opening and closing tabs they return to where \
             they were.</p><table id=\"counts\">{}</table>",
            crate::VERSION,
            crate::chromium_version(),
            esc(&self.chromium_check_text()),
            String::from_utf8_lossy(cef::sys::CEF_VERSION).trim_end_matches('\0'),
            esc(&hardening.sandbox_text()),
            esc(&hardening.site_isolation_text()),
            std::env::consts::OS,
            std::env::consts::ARCH,
            esc(&dir.to_string_lossy()),
            esc(&dir.join("config.toml").to_string_lossy()),
            esc(&dir.join("cache").join("cef").to_string_lossy()),
            esc(&crate::store::describe()),
            esc(&self.user_agent()),
            self.debug_counts()
                .into_iter()
                .map(|(k, v)| format!("<tr><td class=\"k\">{k}</td><td>{v}</td></tr>"))
                .collect::<String>(),
        );
        page("Version", &body)
    }

    /// `ermine://version`'s counters: the size of every collection that lives as long as
    /// the browser, across all windows.
    pub(super) fn debug_counts(&self) -> Vec<(&'static str, usize)> {
        let windows = || {
            std::iter::once((&self.tabs, &self.closing_panes, &self.closed_tabs)).chain(
                self.others
                    .iter()
                    .map(|o| (&o.tabs, &o.closing_panes, &o.closed_tabs)),
            )
        };
        let panes = || {
            windows().flat_map(|(tabs, closing, _)| {
                tabs.iter().flat_map(|t| t.panes().iter()).chain(closing)
            })
        };
        let (history, history_bytes) = self.history.size();
        let (log, log_bytes) = crate::logbuf::size();
        let mut out = vec![
            ("windows", 1 + self.others.len()),
            ("pending windows", self.pending_windows.len()),
            ("tabs", windows().map(|w| w.0.len()).sum()),
            (
                "panes",
                windows()
                    .map(|w| w.0.iter().map(|t| t.len()).sum::<usize>())
                    .sum(),
            ),
            (
                "discarded panes",
                windows()
                    .flat_map(|w| w.0.iter().flat_map(|t| t.panes()))
                    .filter(|p| p.browser.is_none())
                    .count(),
            ),
            ("closing panes", windows().map(|w| w.1.len()).sum()),
            ("closed tabs (undo)", windows().map(|w| w.2.len()).sum()),
            ("pending popups", self.pending_popups.len()),
            (
                "devtools observers",
                panes().filter(|p| p.devtools.is_some()).count(),
            ),
            ("page scripts", panes().map(|p| p.page_scripts.len()).sum()),
            ("devtools calls pending", self.pending_js.len()),
            ("deferred calls", DEFERRED.with(|d| d.borrow().len())),
            ("later commands", self.delayed.len()),
            (
                "prompts",
                self.prompts.len() + self.active_prompt.is_some() as usize,
            ),
            ("downloads", self.downloads.len()),
            ("download destinations", self.pending_dests.len()),
            ("hint sessions", self.hinting.is_some() as usize),
            ("marks", self.marks.len()),
            ("macros", self.macros.len()),
            ("command history", self.cmd_history.len()),
            (
                "completion items",
                self.completion.as_ref().map_or(0, |c| c.len()),
            ),
            ("history entries", history),
            ("history bytes", history_bytes),
            ("log lines", log),
            ("log bytes", log_bytes),
        ];
        out.extend(self.rpc_counts());
        out.push(("rpc writers", crate::rpc::writers()));
        out.push(("fetches", crate::fetch::in_flight()));
        out.push(("external urls", EXTERNAL_URLS.lock().map_or(0, |u| u.len())));
        out
    }

    fn page_log(&self, query: &str) -> Page {
        let level = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("level="))
            .unwrap_or("")
            .to_ascii_uppercase();
        let lines = crate::logbuf::lines();
        let keep = |l: &String| match level.as_str() {
            "ERROR" => l.contains("ERROR"),
            "WARN" | "WARNING" => l.contains("WARN") || l.contains("ERROR"),
            "INFO" => !l.contains("DEBUG") && !l.contains("TRACE"),
            _ => true,
        };
        let text: Vec<String> = lines.iter().filter(|l| keep(l)).map(|l| esc(l)).collect();
        let body = format!(
            "<h1>Log</h1><p class=\"desc\">{} lines. Levels: <a href=\"ermine://log?level=error\">error</a> \
             <a href=\"ermine://log?level=warn\">warn</a> <a href=\"ermine://log?level=info\">info</a> \
             <a href=\"ermine://log\">all</a>. Set <code>RUST_LOG=ermine=debug</code> for more. \
             <a href=\"ermine://plainlog\">Plain text</a>.</p><pre>{}</pre>",
            text.len(),
            text.join("\n")
        );
        page("Log", &body)
    }

    fn page_settings(&self) -> Page {
        let mut body = String::from(
            "<h1>Settings</h1><p class=\"desc\">Changed values are highlighted. Edit with \
             <code>:set name value</code> or in <code>config.toml</code>; \
             <code>config.example.toml</code> next to it lists every setting at its default, \
             ready to copy.</p><table>\
             <tr><th>Setting</th><th>Value</th><th>Description</th></tr>",
        );
        for s in ermine_core::settings::SETTINGS.iter() {
            let changed = self.core.config.is_customized(s.name);
            body.push_str(&format!(
                "<tr{}><td class=\"k\">{}</td><td class=\"m\">{}</td><td class=\"desc\">{}</td></tr>",
                if changed { " class=\"changed\"" } else { "" },
                esc(s.name),
                esc(&self.core.config.get(s.name).to_string()),
                esc(s.desc.lines().next().unwrap_or(""))
            ));
        }
        body.push_str("</table>");
        page("Settings", &body)
    }

    fn page_bindings(&self) -> Page {
        let mut body = String::from("<h1>Bindings</h1>");
        let cfg = self.core.modeman.config();
        for (mode, bindings) in &cfg.bindings {
            if bindings.is_empty() {
                continue;
            }
            body.push_str(&format!("<h2>{}</h2>", esc(mode)));
            body.push_str(&rows(bindings.iter().map(|(k, c)| (k.to_string(), esc(c)))));
        }
        if !cfg.key_mappings.is_empty() {
            body.push_str("<h2>Key mappings</h2>");
            body.push_str(&rows(
                cfg.key_mappings
                    .iter()
                    .map(|(f, t)| (f.to_string(), esc(&t.to_string()))),
            ));
        }
        page("Bindings", &body)
    }

    fn page_configdiff(&self) -> Page {
        let changed: Vec<(String, String)> = ermine_core::settings::SETTINGS
            .iter()
            .filter(|s| self.core.config.is_customized(s.name))
            .map(|s| {
                (
                    s.name.to_string(),
                    esc(&self.core.config.get(s.name).to_string()),
                )
            })
            .collect();
        let mut body = String::from("<h1>Changed settings</h1>");
        body.push_str(&rows(changed.into_iter()));
        page("Config diff", &body)
    }

    fn page_help(&self, topic: &str) -> Page {
        let topic = topic.trim_start_matches(':');
        if let Some((_, title, html)) = help_doc(topic) {
            return page(title, &format!("<div class=\"doc\">{html}</div>"));
        }
        if !topic.is_empty() {
            if let Some(spec) = self.core.registry.get(topic) {
                let mut body = format!("<h1>:{}</h1><p>{}</p>", esc(&spec.name), esc(&spec.desc));
                if spec.not_implemented {
                    body.push_str("<p class=\"desc\"><b>Not implemented in Ermine yet.</b></p>");
                }
                body.push_str("<h2>Arguments</h2>");
                body.push_str(&rows(spec.args.iter().map(|a| {
                    let name = if a.is_flag() {
                        format!("--{}", a.name)
                    } else {
                        a.name.clone()
                    };
                    (name, esc(&a.desc))
                })));
                return page(&format!(":{}", spec.name), &body);
            }
            if let Some(s) = ermine_core::settings::SETTINGS
                .iter()
                .find(|s| s.name == topic)
            {
                let body = format!(
                    "<h1>{}</h1><p>{}</p><table><tr><td class=\"k\">type</td><td>{}</td></tr>\
                     <tr><td class=\"k\">default</td><td class=\"m\">{}</td></tr>\
                     <tr><td class=\"k\">current</td><td class=\"m\">{}</td></tr></table>",
                    esc(s.name),
                    esc(s.desc).replace('\n', "<br>"),
                    esc(s.ty),
                    esc(&ermine_core::settings::default_value(s.name)
                        .map(|v| v.to_string())
                        .unwrap_or_default()),
                    esc(&self.core.config.get(s.name).to_string()),
                );
                return page(s.name, &body);
            }
            return Page::not_found(&format!("help topic {topic}"));
        }
        let keys = self
            .first_key("normal", "keys")
            .map_or_else(|| ":keys".to_string(), |k| key_label(&k).to_string());
        // The `:keys` list as text, in the layout every klugutils product shares.
        let key_help = ermine_core::help::KeyHelp::build(
            &self.all_bindings(),
            &self.core.registry,
            cfg!(target_os = "macos"),
        );
        let mut body = format!(
            "<h1>Help</h1><p>Coming from Chrome? <a href=\"ermine://help/guide#coming-from-chrome\">\
             Chrome's shortcuts and Ermine's</a>, and bookmark folders step by step. \
             <code>{0}</code> searches every key by what it does (back, find, copy, folder).</p>\
             <details id=\"keys\"><summary>Every key in effect by topic, as <code>{0}</code> lists \
             them</summary><pre>{1}</pre></details>\
             <h2 id=\"guides\">Guides</h2>",
            esc(&keys),
            esc(&key_help.help.render(100))
        );
        body.push_str(&rows_html(ermine_core::docs::HELP_PAGES.iter().map(
            |(topic, _, title)| {
                (
                    format!("<a href=\"ermine://help/{topic}\">{}</a>", esc(title)),
                    format!("<code>:help {topic}</code>"),
                )
            },
        )));
        body.push_str(
            "<p>Ermine follows qutebrowser's commands, bindings and settings. \
             <code>:help :command</code> or <code>:help setting.name</code> opens one topic.</p>\
             <h2 id=\"commands\">Commands</h2>",
        );
        let mut specs: Vec<_> = self.core.registry.iter().collect();
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        body.push_str(&rows_html(specs.iter().map(|s| {
            (
                format!("<a href=\"ermine://help/{0}\">:{0}</a>", esc(&s.name)),
                esc(&s.desc),
            )
        })));
        body.push_str("<h2 id=\"settings\">Settings</h2>");
        body.push_str(&rows_html(ermine_core::settings::SETTINGS.iter().map(
            |s| {
                (
                    format!("<a href=\"ermine://help/{0}\">{0}</a>", esc(s.name)),
                    esc(s.desc.lines().next().unwrap_or("")),
                )
            },
        )));
        page("Help", &body)
    }

    fn page_spawn_output(&self) -> Page {
        let Some((used, cmdline, stdout, stderr)) = &self.spawn_output else {
            return page(
                "Command output",
                "<h1>Command output</h1><p class=\"empty\">Nothing has been run with <code>:spawn --output</code> yet.</p>",
            );
        };
        used.set(std::time::Instant::now());
        let body = format!(
            "<h1>{}</h1><h2>stdout</h2><pre>{}</pre><h2>stderr</h2><pre>{}</pre>",
            esc(cmdline),
            esc(stdout),
            esc(stderr)
        );
        page("Command output", &body)
    }
}

/// The user docs bundled for `ermine://help/<topic>` (`docs::HELP_PAGES`).
const HELP_SOURCES: &[(&str, &str)] = &[
    ("cheatsheet", include_str!("../../../../docs/CHEATSHEET.md")),
    ("guide", include_str!("../../../../docs/GUIDE.md")),
    ("config", include_str!("../../../../docs/CONFIG.md")),
    (
        "qutebrowser",
        include_str!("../../../../docs/QUTEBROWSER.md"),
    ),
    (
        "troubleshooting",
        include_str!("../../../../docs/TROUBLESHOOTING.md"),
    ),
    ("sso", include_str!("../../../../docs/SSO.md")),
];

/// A bundled doc as `(topic, title, HTML)`, its links pointed at the help pages.
fn help_doc(topic: &str) -> Option<(&'static str, &'static str, String)> {
    let (topic, _, title) = ermine_core::docs::HELP_PAGES
        .iter()
        .find(|(t, _, _)| *t == topic)?;
    let (_, src) = HELP_SOURCES.iter().find(|(t, _)| t == topic)?;
    let html = ermine_core::markdown::to_html_with(src, &ermine_core::docs::help_link);
    Some((topic, title, html))
}

/// A link that runs `cmd` through `ermine://bookmarks/do` (`Shell::page_action`).
fn action(cmd: &str, token: &str, text: &str) -> String {
    action_on("bookmarks", cmd, token, text)
}

/// A link that runs `cmd` through `ermine://<page>/do` (`Shell::page_action`); `text` is
/// HTML.
fn action_on(page: &str, cmd: &str, token: &str, text: &str) -> String {
    format!(
        "<a class=\"act\" href=\"ermine://{page}/do?token={token}&amp;cmd={}\">{text}</a>",
        super::urlmarks::percent_encode(cmd)
    )
}

/// A theme's colours as the themes page shows them: its tab bar (a selected and an
/// unselected tab), its statusbar with the mode colours, its completion (a category
/// header, the selected row) and a hint label. Inline styles from the theme's own values,
/// not the user's.
fn swatches(t: &ermine_core::themes::Theme) -> String {
    let c = |key: &str| {
        t.color(key)
            .map(ermine_core::themes::css)
            .unwrap_or_else(|| "transparent".into())
    };
    let chip = |fg: &str, bg: &str, text: &str| {
        format!(
            "<span class=\"chip-s\" style=\"color:{};background:{}\">{text}</span>",
            c(fg),
            c(bg)
        )
    };
    let strip = |bg: &str, chips: &[String]| {
        format!(
            "<span class=\"strip\" style=\"background:{}\">{}</span>",
            c(bg),
            chips.concat()
        )
    };
    let modes: Vec<String> = [
        ("insert", "INSERT"),
        ("passthrough", "PASSTHROUGH"),
        ("caret", "CARET"),
        ("private", "[private]"),
    ]
    .iter()
    .map(|(mode, label)| {
        chip(
            &format!("colors.statusbar.{mode}.fg"),
            &format!("colors.statusbar.{mode}.bg"),
            label,
        )
    })
    .chain([chip(
        "colors.statusbar.url.success.https.fg",
        "colors.statusbar.normal.bg",
        "https://example.com",
    )])
    .collect();
    [
        strip(
            "colors.tabs.bar.bg",
            &[
                chip(
                    "colors.tabs.selected.odd.fg",
                    "colors.tabs.selected.odd.bg",
                    "1: tab",
                ),
                chip("colors.tabs.even.fg", "colors.tabs.even.bg", "2: tab"),
            ],
        ),
        strip("colors.statusbar.normal.bg", &modes),
        strip(
            "colors.completion.even.bg",
            &[
                chip(
                    "colors.completion.category.fg",
                    "colors.completion.category.bg",
                    "Category",
                ),
                chip(
                    "colors.completion.item.selected.fg",
                    "colors.completion.item.selected.bg",
                    "selected",
                ),
                chip("colors.hints.fg", "colors.hints.bg", "fj"),
            ],
        ),
    ]
    .concat()
}

/// The themes page's own style (the variables exist only under a theme with page colours).
const THEMES_EXTRA: &str = "<style>.themes{display:flex;flex-direction:column;gap:.6em;margin:1em 0}\
.themes a.act{display:flex;flex-wrap:wrap;align-items:center;gap:.3em .8em;padding:.6em .8em;\
border:1px solid var(--border,#ccc);border-radius:.5em;color:inherit;text-decoration:none}\
.themes a.act:hover{border-color:var(--muted,#888)}\
.themes a.cur{border-width:2px;border-color:var(--accent,#1a0dab)}\
.themes .tname{font-weight:600;min-width:10em}.themes .desc{flex:1 1 16em}\
.themes .strip{display:inline-flex;gap:.3em;padding:.25em .4em;border-radius:.3em;\
font-family:monospace;font-size:.85em}\
.chip-s{padding:0 .4em;border-radius:.2em;white-space:nowrap}\
.count{color:#777;font-size:.85em;background:#eee;border-radius:.6em;padding:0 .5em}\
@media (prefers-color-scheme: dark){.themes a.act{border-color:var(--border,#444)}\
.themes a.cur{border-color:var(--accent,#8ab4f8)}.count{background:#2a2a2e;color:#aaa}}</style>";

/// The tabs page's own style: panes indented under their tab.
const TABS_EXTRA: &str = "<style>table.tabs td.k{width:4em}table.tabs td.u{color:#777;\
font-size:.85em;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;width:40%}\
table.tabs tr.tab td{padding-top:.4em}table.tabs tr.pane td.k{padding-left:1.2em;color:#888}\
table.tabs td.p{padding-left:1.2em;border-left:1px solid #ddd}\
.count{color:#777;font-size:.85em;background:#eee;border-radius:.6em;padding:0 .5em;margin-left:.4em}\
@media (prefers-color-scheme: dark){.count{background:#2a2a2e;color:#aaa}\
table.tabs td.p{border-color:#444}}</style>";

/// A folder argument as completion would insert it (quoted when it has spaces).
fn quote_arg(s: &str) -> String {
    if s.contains(char::is_whitespace) {
        format!("\"{}\"", s.replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

/// What to type in `:bookmark-jump` for a row (`paths`' levels): the folders' labels
/// dimmed, the row's own label bold when it is the bookmark's own key.
fn key_html(path: &[String], own: bool) -> String {
    let Some((last, folders)) = path.split_last() else {
        return String::new();
    };
    let last = if own {
        format!("<b>{}</b>", esc(last))
    } else {
        esc(last)
    };
    format!(
        "<kbd class=\"jk\"><span class=\"kp\">{}</span>{last}</kbd> ",
        esc(&folders.concat())
    )
}

/// The bookmarks directly in `folder`, one row each with its `:bookmark-jump` keys and
/// key, move and delete actions; the row's `data-s` (title, URL, folder) is what the
/// filter box searches.
fn bookmark_rows(
    b: &ermine_core::urlmarks::Bookmarks,
    folder: &str,
    token: &str,
    paths: &ermine_core::bookmark_jump::KeyPaths,
) -> String {
    let mut out = String::new();
    for m in b.iter().filter(|m| m.folder == folder) {
        let search = format!("{} {} {}", m.title, m.url, m.folder).to_lowercase();
        let keys = paths.bookmarks.get(&m.url).map_or(&[][..], Vec::as_slice);
        out.push_str(&format!(
            "<tr data-s=\"{}\"><td class=\"t\">{}{}</td><td class=\"u\">{}</td>\
             <td class=\"acts\">{} {} {}</td></tr>",
            esc(&search),
            key_html(keys, !m.key.is_empty()),
            link(&m.url, &m.title),
            esc(&m.url),
            action(&format!("bookmark-key --url {}", m.url), token, "key"),
            action(&format!("bookmark-move {}", m.url), token, "move"),
            action(&format!("bookmark-del {}", m.url), token, "delete"),
        ));
    }
    if out.is_empty() {
        return out;
    }
    format!("<table class=\"bm\">{out}</table>")
}

/// A collapsible folder (`<details>`, so hints open it) with its count, rename/delete
/// actions, its bookmarks and its subfolders.
fn folder_html(
    b: &ermine_core::urlmarks::Bookmarks,
    folder: &str,
    token: &str,
    paths: &ermine_core::bookmark_jump::KeyPaths,
) -> String {
    let name = folder.rsplit('/').next().unwrap_or(folder);
    let keys = paths.folders.get(folder).map_or(&[][..], Vec::as_slice);
    let mut out = format!(
        "<details data-folder=\"{}\"><summary>{}<span class=\"fname\">{}</span> \
         <span class=\"count\">{}</span> <span class=\"acts\">{} {}</span></summary>\
         <div class=\"fbody\">",
        esc(folder),
        key_html(keys, false),
        esc(name),
        b.count_in(folder),
        action(
            &format!(
                "cmd-set-text :bookmark-folder-rename {} {}",
                quote_arg(folder),
                quote_arg(folder)
            ),
            token,
            "rename"
        ),
        action(&format!("bookmark-folder-del {folder}"), token, "delete"),
    );
    let rows = bookmark_rows(b, folder, token, paths);
    let subs: Vec<&String> = b.subfolders(folder).collect();
    if rows.is_empty() && subs.is_empty() {
        out.push_str("<p class=\"empty\">Empty.</p>");
    }
    out.push_str(&rows);
    for sub in subs {
        out.push_str(&folder_html(b, sub, token, paths));
    }
    out.push_str("</div></details>");
    out
}

/// The bookmarks page's own style and filter script. The filter text and the open folders
/// survive the reload that follows every change (`sessionStorage`).
const BOOKMARKS_EXTRA: &str = "<style>\
#filter{width:100%;font-size:1em;padding:.4em .7em;border:1px solid #ccc;border-radius:.4em;\
box-sizing:border-box;margin:.2em 0 .4em;background:#fff}\
table.bm td.t{width:40%}table.bm td.u{color:#777;font-size:.85em;overflow:hidden;\
text-overflow:ellipsis;white-space:nowrap}table.bm td.acts{width:8em;text-align:right}\
details{margin:.15em 0}details .fbody{margin-left:1.2em;border-left:1px solid #ddd;padding-left:.6em}\
summary{cursor:pointer;padding:.15em 0}summary .fname{font-weight:600}\
.count{color:#777;font-size:.85em;background:#eee;border-radius:.6em;padding:0 .5em}\
.acts a.act{color:#888;font-size:.8em;margin-left:.6em}.acts a.act:hover{color:#1a0dab}\
p.warn{background:#fde8e8;border:1px solid #e0a0a0;padding:.5em .8em}\
kbd.jk{font-family:monospace;font-size:.85em;padding:0 .35em;margin-right:.2em;border:1px solid #ccc;\
border-radius:.3em;background:#f6f6f6}kbd.jk .kp{opacity:.55}\
@media (prefers-color-scheme: dark){kbd.jk{background:#26262b;border-color:#444}#filter{background:#26262b;color:#eee;border-color:#444}\
.count{background:#2a2a2e;color:#aaa}details .fbody{border-color:#444}\
p.warn{background:#3a2020;border-color:#704040}}</style>\
<script>(function(){\
var f=document.getElementById('filter'),key='ermine-bookmarks';if(!f)return;\
function all(s){return Array.prototype.slice.call(document.querySelectorAll(s));}\
function save(){try{var st={q:f.value};if(!f.value.trim()){st.open=all('details[open]')\
.map(function(d){return d.dataset.folder;});}else{var old=JSON.parse(sessionStorage.getItem(key)||'{}');\
st.open=old.open||[];}sessionStorage.setItem(key,JSON.stringify(st));}catch(e){}}\
function apply(){var q=f.value.trim().toLowerCase();\
all('tr[data-s]').forEach(function(r){r.hidden=!!q&&r.dataset.s.indexOf(q)<0;});\
all('details').reverse().forEach(function(d){if(!q){d.hidden=false;return;}\
var hit=d.querySelector('tr[data-s]:not([hidden])')||d.dataset.folder.toLowerCase().indexOf(q)>=0;\
d.hidden=!hit;if(hit)d.open=true;});}\
try{var st=JSON.parse(sessionStorage.getItem(key)||'{}');(st.open||[]).forEach(function(n){\
all('details').forEach(function(d){if(d.dataset.folder===n)d.open=true;});});\
if(st.q)f.value=st.q;}catch(e){}\
f.addEventListener('input',function(){apply();save();});\
document.addEventListener('toggle',save,true);apply();})();</script>";

/// A two-column table; the first column is escaped, the second is HTML.
fn rows(items: impl Iterator<Item = (String, String)>) -> String {
    rows_html(items.map(|(k, v)| (esc(&k), v)))
}

/// A two-column table with HTML in both columns (the help index's links). `rows` used to
/// pass any key starting with `<a ` through unescaped, so a quickmark named that way put
/// its markup on `ermine://bookmarks`.
fn rows_html(items: impl Iterator<Item = (String, String)>) -> String {
    let mut out = String::from("<table>");
    let mut n = 0;
    for (k, v) in items {
        out.push_str(&format!("<tr><td class=\"k\">{k}</td><td>{v}</td></tr>"));
        n += 1;
    }
    out.push_str("</table>");
    if n == 0 {
        return "<p class=\"empty\">None yet.</p>".into();
    }
    out
}

/// The host of an http(s) URL, without a `www.` prefix; None for other schemes.
fn site_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.strip_prefix("www.").unwrap_or(host);
    (!host.is_empty()).then_some(host)
}

/// Shortcut tiles under a heading; nothing when `items` is empty. Each item is
/// `(label, url)`: the label is the quickmark name, bookmark title or page title.
fn tiles(heading: &str, items: &[(String, String)]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut out = format!("<h2>{}</h2><div class=\"tiles\">", esc(heading));
    for (label, url) in items {
        let host = site_host(url);
        let shown = if label.trim().is_empty() {
            host.unwrap_or(url).to_string()
        } else {
            label.clone()
        };
        let initial = shown
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "·".into());
        let icon = match host {
            // The favicon covers the initial once it loads; a missing one is removed. Only
            // for https sites: an http request would show the network which sites are on
            // this page each time it opens. No referrer, and the site's cookies stay home
            // (a third-party request from an `ermine://` page).
            Some(h) if url.starts_with("https://") => format!(
                "<img src=\"https://{}/favicon.ico\" alt=\"\" referrerpolicy=\"no-referrer\" \
                 onerror=\"this.remove()\">",
                esc(h)
            ),
            _ => String::new(),
        };
        out.push_str(&format!(
            "<a class=\"tile\"{} title=\"{}\"><span class=\"icon\">\
             <span class=\"ini\">{}</span>{icon}</span><span class=\"name\">{}</span>\
             <span class=\"host\">{}</span></a>",
            href_attr(url),
            esc(url),
            esc(&initial),
            esc(&shown),
            esc(host.unwrap_or(""))
        ));
    }
    out.push_str("</div>");
    out
}

/// A GET form for a searchengine template of the form `base?...&name={}` (the query must be
/// the last parameter, as it is for the common engines); None for other shapes.
fn search_form(template: &str) -> Option<String> {
    let (head, tail) = template.split_once("{}")?;
    if !tail.is_empty() || template.matches("{}").count() != 1 {
        return None;
    }
    let (base, params) = head.split_once('?')?;
    let (fixed, name) = params.rsplit_once('&').unwrap_or(("", params));
    let name = name.strip_suffix('=')?;
    if name.is_empty() || !base.starts_with("http") {
        return None;
    }
    let mut hidden = String::new();
    for kv in fixed.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        hidden.push_str(&format!(
            "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
            esc(k),
            esc(v)
        ));
    }
    Some(format!(
        "<form class=\"search\" action=\"{}\" method=\"get\">{hidden}\
         <input type=\"search\" name=\"{}\" placeholder=\"Search\" autocomplete=\"off\">\
         </form>",
        esc(base),
        esc(name)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every help page in `docs::HELP_PAGES` is bundled and renders.
    #[test]
    fn help_docs_are_bundled() {
        assert_eq!(HELP_SOURCES.len(), ermine_core::docs::HELP_PAGES.len());
        for (topic, _, title) in ermine_core::docs::HELP_PAGES {
            let (_, t, html) = help_doc(topic).unwrap_or_else(|| panic!("{topic}"));
            assert_eq!(t, *title);
            assert!(html.starts_with("<h1 id="), "{topic}");
            assert!(
                !html.contains("href=\"GUIDE.md"),
                "{topic}: link not rewritten"
            );
        }
    }

    #[test]
    fn hosts() {
        assert_eq!(
            site_host("https://www.example.com/a?b"),
            Some("example.com")
        );
        assert_eq!(site_host("http://user@host:8080/"), Some("host:8080"));
        assert_eq!(site_host("ermine://start"), None);
        assert_eq!(site_host("https://"), None);
    }

    #[test]
    fn search_forms() {
        let f = search_form("https://duckduckgo.com/?q={}").unwrap();
        assert!(f.contains("action=\"https://duckduckgo.com/\""));
        assert!(f.contains("name=\"q\""));
        let f = search_form("https://www.google.com/search?hl=en&q={}").unwrap();
        assert!(f.contains("name=\"hl\" value=\"en\""));
        assert!(search_form("https://x.com/{}/y").is_none());
        assert!(search_form("https://x.com/{}").is_none());
        assert!(search_form("https://x.com/?q={}&a={}").is_none());
    }

    #[test]
    fn tile_markup() {
        let t = tiles("Quickmarks", &[("gh".into(), "https://github.com/".into())]);
        assert!(t.contains("<h2>Quickmarks</h2>"));
        assert!(t.contains("href=\"https://github.com/\""));
        assert!(t.contains("src=\"https://github.com/favicon.ico\""));
        assert!(t.contains("<span class=\"ini\">G</span>"));
        assert!(t.contains("<span class=\"host\">github.com</span>"));
        assert_eq!(tiles("Bookmarks", &[]), "");
        let t = tiles("x", &[("".into(), "ermine://help".into())]);
        assert!(t.contains("<span class=\"name\">ermine://help</span>"));
        assert!(!t.contains("<img"));
        let t = tiles("x", &[("js".into(), " JavaScript:alert(1)".into())]);
        assert!(!t.contains("href"), "{t}");
    }

    /// Stored values reach the pages escaped, and script URLs are never links.
    #[test]
    fn escaping() {
        assert_eq!(
            esc("<a href='x' onclick=\"y\">&"),
            "&lt;a href=&#39;x&#39; onclick=&quot;y&quot;&gt;&amp;"
        );
        assert_eq!(
            link("https://a.example/?q=\"><script>", "t<b>"),
            "<a href=\"https://a.example/?q=&quot;&gt;&lt;script&gt;\">t&lt;b&gt;</a>"
        );
        assert_eq!(link("javascript:alert(1)", "bm"), "<a>bm</a>");
        assert_eq!(link("data:text/html,x", ""), "<a>data:text/html,x</a>");
        // The first column is always text now, even when it looks like a link.
        let r = rows(std::iter::once((
            "<a href=x onmouseover=alert(1)>".to_string(),
            "v".to_string(),
        )));
        assert!(r.contains("&lt;a href=x onmouseover=alert(1)&gt;"), "{r}");
        let r = rows_html(std::iter::once((
            "<a href=\"ermine://help\">h</a>".into(),
            "v".into(),
        )));
        assert!(r.contains("<a href=\"ermine://help\">h</a>"));
    }

    /// The start page's key chips: the bound key, a step per mode, the command when
    /// unbound, everything escaped.
    #[test]
    fn bookmark_keys_markup() {
        let path = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            key_html(&path(&["a", "jk"]), true),
            "<kbd class=\"jk\"><span class=\"kp\">a</span><b>jk</b></kbd> "
        );
        assert_eq!(
            key_html(&path(&["<"]), false),
            "<kbd class=\"jk\"><span class=\"kp\"></span>&lt;</kbd> "
        );
        assert_eq!(key_html(&[], false), "");
    }

    #[test]
    fn getting_around_chips() {
        let html = getting_around(|mode, command| match (mode, command) {
            ("normal", "back") => Some("<Alt-Left>".into()),
            ("normal", "mode-enter caret") => Some("v".into()),
            ("caret", "yank selection") => Some("y".into()),
            ("normal", "keys") => Some("<F1>".into()),
            ("normal", "hint") => Some("x<b>".into()),
            _ => None,
        });
        assert!(html.contains("<kbd>Alt-Left</kbd> back"), "{html}");
        assert!(
            html.contains("<kbd>v</kbd> … <kbd>y</kbd> copy text"),
            "{html}"
        );
        assert!(html.contains("<kbd>F1</kbd> every key"), "{html}");
        assert!(html.contains("<kbd>:forward</kbd> forward"), "{html}");
        assert!(
            html.contains("<kbd>x&lt;b&gt;</kbd> follow a link"),
            "{html}"
        );
        assert!(!html.contains("<b>"));
        assert_eq!(key_label("<Ctrl-T>"), "Ctrl-T");
        assert_eq!(key_label("gM"), "gM");
        assert_eq!(key_label("<Space>?"), "<Space>?");
    }

    /// Only a change of the pages' style counts (an unrelated setting pushes nothing), and
    /// the live update writes the same text into the same element a render carries.
    #[test]
    fn theme_changes_reach_open_pages() {
        let mut cfg = Config::new();
        sync_theme(&cfg);
        let plain = String::from_utf8(page("t", "").body).unwrap();
        assert!(plain.contains("<style id=\"ermine-theme\"></style>"));
        assert!(!sync_theme(&cfg), "nothing changed");
        cfg.set_str("colors.theme", "nord", None, Scope::Temp)
            .unwrap();
        assert!(sync_theme(&cfg));
        assert!(!sync_theme(&cfg));
        cfg.set_str("tabs.show", "never", None, Scope::Temp)
            .unwrap();
        assert!(!sync_theme(&cfg), "an unrelated setting");
        let css = THEME_STYLE.with(|s| s.borrow().clone());
        assert!(css.starts_with(":root{color-scheme:dark;--bg:"), "{css}");
        let html = String::from_utf8(page("t", "").body).unwrap();
        assert!(html.contains(&format!("<style id=\"ermine-theme\">{css}</style>")));
        let js = theme_js();
        assert!(js.contains("getElementById(\"ermine-theme\")"), "{js}");
        assert!(js.contains(&serde_json::to_string(&css).unwrap()), "{js}");
        // Back to the default theme: the pages drop the theme's style.
        cfg.set_str("colors.theme", "ermine", None, Scope::Temp)
            .unwrap();
        assert!(sync_theme(&cfg));
        assert!(theme_js().contains("s.textContent=\"\""));
        assert!(is_page_url("ermine://start") && is_page_url("qute://settings"));
        assert!(!is_page_url("https://ermine.example/"));
    }

    #[test]
    fn times() {
        assert_eq!(time_str(0), "1970-01-01 00:00 UTC");
        assert_eq!(time_str(1_700_000_000), "2023-11-14 22:13 UTC");
    }
}
