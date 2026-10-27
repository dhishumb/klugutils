//! The `ermine://` pages (qutebrowser's `qute://`): rendered from shell state on the main
//! thread for `crate::scheme`. Plain HTML, one shared stylesheet, no scripts except where a
//! page needs one (`back`).

use super::*;
use crate::scheme::Page;

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const CSS: &str = "body{font-family:sans-serif;margin:2em auto;max-width:72em;padding:0 1em;\
color:#222;background:#fafafa;line-height:1.4;overflow-wrap:anywhere}h1{font-size:1.4em}h2{font-size:1.1em;\
border-bottom:1px solid #ccc;padding-bottom:.2em;margin-top:1.6em}table{border-collapse:collapse;\
width:100%;table-layout:fixed}td,th{padding:.15em .8em .15em 0;vertical-align:top;text-align:left}\
td.k{color:#555;font-family:monospace;width:30%}td.m{font-family:monospace}\
a{color:#1a0dab;text-decoration:none}a:hover{text-decoration:underline}p.empty{color:#888}\
pre{white-space:pre-wrap;background:#fff;border:1px solid #ddd;padding:1em;font-size:.9em}\
tr.changed td{background:#fff6d6}nav a{margin-right:1em}code{background:#eee;padding:0 .2em}\
.desc{color:#555;font-size:.9em}";

fn page(title: &str, body: &str) -> Page {
    Page::html(format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title><style>{CSS}</style>\
         </head><body><nav><a href=\"ermine://start\">start</a><a href=\"ermine://bookmarks\">bookmarks</a>\
         <a href=\"ermine://history\">history</a><a href=\"ermine://tabs\">tabs</a>\
         <a href=\"ermine://settings\">settings</a><a href=\"ermine://bindings\">bindings</a>\
         <a href=\"ermine://help\">help</a><a href=\"ermine://version\">version</a>\
         <a href=\"ermine://log\">log</a></nav>{body}</body></html>",
        esc(title)
    ))
}

fn link(url: &str, text: &str) -> String {
    let text = if text.is_empty() { url } else { text };
    format!("<a href=\"{}\">{}</a>", esc(url), esc(text))
}

fn time_str(atime: i64) -> String {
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
    /// Render `url` (`ermine://path?query#fragment`; `qute://` is accepted too).
    pub fn render_page(&mut self, url: &str) -> Page {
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
            "bookmarks" => self.page_bookmarks(),
            "tabs" => self.page_tabs(),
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
            _ => Page::not_found(url),
        }
    }

    fn page_start(&self) -> Page {
        let mut body = String::from("<h1>Ermine</h1>");
        body.push_str("<h2>Quickmarks</h2>");
        body.push_str(&rows(
            self.urlmarks
                .quickmarks
                .iter()
                .map(|(n, u)| (n.to_string(), link(u, u))),
        ));
        body.push_str("<h2>Bookmarks</h2>");
        body.push_str(&rows(
            self.urlmarks
                .bookmarks
                .iter()
                .map(|(u, t)| (t.to_string(), link(u, u))),
        ));
        body.push_str("<h2>Recent history</h2>");
        body.push_str(&rows(
            self.history
                .recent(20)
                .iter()
                .map(|e| (time_str(e.atime), link(&e.url, &e.title))),
        ));
        page("Ermine", &body)
    }

    fn page_bookmarks(&self) -> Page {
        let mut body = String::from("<h1 id=\"quickmarks\">Quickmarks</h1>");
        body.push_str(&rows(
            self.urlmarks
                .quickmarks
                .iter()
                .map(|(n, u)| (n.to_string(), link(u, u))),
        ));
        body.push_str("<h1 id=\"bookmarks\">Bookmarks</h1>");
        body.push_str(&rows(
            self.urlmarks
                .bookmarks
                .iter()
                .map(|(u, t)| (t.to_string(), link(u, u))),
        ));
        page("Bookmarks", &body)
    }

    fn page_tabs(&self) -> Page {
        let mut body = String::from("<h1>Tabs</h1>");
        body.push_str(&rows(self.tabs.iter().enumerate().map(|(i, t)| {
            let mark = if i == self.current { " (current)" } else { "" };
            (format!("{}{mark}", i + 1), link(&t.url, &t.title))
        })));
        page("Tabs", &body)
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
        body.push_str(&rows(
            entries
                .iter()
                .map(|e| (time_str(e.atime), link(&e.url, &e.title))),
        ));
        page("History", &body)
    }

    fn page_version(&self) -> Page {
        let dir = crate::ermine_dir();
        let body = format!(
            "<h1>Version</h1><table>\
             <tr><td class=\"k\">ermine</td><td>{}</td></tr>\
             <tr><td class=\"k\">chromium</td><td>{}</td></tr>\
             <tr><td class=\"k\">cef</td><td>{}</td></tr>\
             <tr><td class=\"k\">platform</td><td>{} {}</td></tr>\
             <tr><td class=\"k\">home</td><td class=\"m\">{}</td></tr>\
             <tr><td class=\"k\">config</td><td class=\"m\">{}</td></tr>\
             <tr><td class=\"k\">profile</td><td class=\"m\">{}</td></tr>\
             <tr><td class=\"k\">user agent</td><td class=\"m\">{}</td></tr>\
             </table>",
            crate::VERSION,
            cef::sys::CHROME_VERSION_MAJOR,
            String::from_utf8_lossy(cef::sys::CEF_VERSION).trim_end_matches('\0'),
            std::env::consts::OS,
            std::env::consts::ARCH,
            esc(&dir.to_string_lossy()),
            esc(&dir.join("config.toml").to_string_lossy()),
            esc(&dir.join("cache").join("cef").to_string_lossy()),
            esc(&self.user_agent()),
        );
        page("Version", &body)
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
             <code>:set name value</code> or in <code>config.toml</code>.</p><table>\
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
            body.push_str(&rows(
                bindings
                    .iter()
                    .map(|(k, c)| (k.to_string(), esc(c))),
            ));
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
        if !topic.is_empty() {
            if let Some(spec) = self.core.registry.get(topic) {
                let mut body = format!("<h1>:{}</h1><p>{}</p>", esc(&spec.name), esc(&spec.desc));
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
        let mut body = String::from(
            "<h1>Help</h1><p>Ermine follows qutebrowser's commands, bindings and settings. \
             <code>:help :command</code> or <code>:help setting.name</code> opens one topic.</p>\
             <h2>Commands</h2>",
        );
        let mut specs: Vec<_> = self.core.registry.iter().collect();
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        body.push_str(&rows(specs.iter().map(|s| {
            (
                format!("<a href=\"ermine://help/{0}\">:{0}</a>", esc(&s.name)),
                esc(&s.desc),
            )
        })));
        body.push_str("<h2>Settings</h2>");
        body.push_str(&rows(ermine_core::settings::SETTINGS.iter().map(|s| {
            (
                format!("<a href=\"ermine://help/{0}\">{0}</a>", esc(s.name)),
                esc(s.desc.lines().next().unwrap_or("")),
            )
        })));
        page("Help", &body)
    }

    fn page_spawn_output(&self) -> Page {
        let Some((cmdline, stdout, stderr)) = &self.spawn_output else {
            return page("Command output", "<h1>Command output</h1><p class=\"empty\">Nothing has been run with <code>:spawn --output</code> yet.</p>");
        };
        let body = format!(
            "<h1>{}</h1><h2>stdout</h2><pre>{}</pre><h2>stderr</h2><pre>{}</pre>",
            esc(cmdline),
            esc(stdout),
            esc(stderr)
        );
        page("Command output", &body)
    }
}

/// A two-column table; the first column is escaped, the second is HTML.
fn rows(items: impl Iterator<Item = (String, String)>) -> String {
    let mut out = String::from("<table>");
    let mut n = 0;
    for (k, v) in items {
        out.push_str(&format!(
            "<tr><td class=\"k\">{}</td><td>{}</td></tr>",
            if k.starts_with("<a ") { k } else { esc(&k) },
            v
        ));
        n += 1;
    }
    out.push_str("</table>");
    if n == 0 {
        return "<p class=\"empty\">None yet.</p>".into();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(time_str(0), "1970-01-01 00:00 UTC");
        assert_eq!(time_str(1_700_000_000), "2023-11-14 22:13 UTC");
    }
}
