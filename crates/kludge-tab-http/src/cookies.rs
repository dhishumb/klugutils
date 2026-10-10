//! The sidebar's Cookies view (`C` in the Collections tree, or `H` / `L`
//! through the views): the HTTP profile's cookie jar, editable.
//!
//! ```text
//! ┌ Coll | Profiles | Cookies ─┐
//! │  api.example.com  sid      │
//! │> api.example.com  theme    │
//! │  .example.com     consent  │
//! │┌ theme ──────────────────┐ │
//! ││domain   api.example.com │ │
//! ││path     /               │ │
//! ││value    ********  v     │ │
//! ││expires  2026-11-01 10:00│ │
//! ││flags    secure httponly │ │
//! │└─────────────────────────┘ │
//! └────────────────────────────┘
//! ```
//!
//! Rows are sorted by domain, path and name; values are masked until `v`
//! (which reveals them all, until `v` again or the view is left). `d`
//! deletes the cookie, `D` every cookie of its domain, `X` the whole jar
//! (`y/n`); `e` / `Enter` edits one in a form, `n` adds one. Writes go to
//! the profile row like a `Set-Cookie` does (`save_env_cookies`, no
//! history entry), so the next send uses the jar as edited.

use crossterm::event::{KeyCode, KeyEvent};
use kludge_tab_api::Form;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::popup::{FormKind, Popup};
use crate::profiles::SideView;
use crate::{HttpTab, MASK, Pane, Prompt, StatusKind, StoredCookie, now_secs};

/// The view's state (per tab).
#[derive(Default)]
pub(crate) struct CookieView {
    /// An index into the sorted rows.
    pub cursor: usize,
    /// `v`: values shown.
    pub reveal: bool,
}

/// `secs` (Unix) as `YYYY-MM-DD HH:MM` UTC.
pub(crate) fn date_time(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = kludge_sigv4::civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60
    )
}

/// `YYYY-MM-DD[ HH:MM[:SS]]` (UTC) or Unix seconds; empty = a session
/// cookie.
pub(crate) fn parse_expiry(s: &str) -> Result<Option<i64>, String> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("session") {
        return Ok(None);
    }
    if let Ok(n) = s.parse::<i64>() {
        return Ok(Some(n));
    }
    let bad = || format!("expires `{s}`: YYYY-MM-DD [HH:MM], Unix seconds, or empty");
    let (date, time) = s.split_once([' ', 'T']).unwrap_or((s, "00:00"));
    let mut dp = date.split('-').map(|p| p.parse::<i64>());
    let (Some(Ok(y)), Some(Ok(m)), Some(Ok(d)), None) =
        (dp.next(), dp.next(), dp.next(), dp.next())
    else {
        return Err(bad());
    };
    let mut tp = time
        .trim_end_matches('Z')
        .split(':')
        .map(|p| p.parse::<i64>());
    let hh = tp.next().and_then(Result::ok).unwrap_or(0);
    let mm = tp.next().and_then(Result::ok).unwrap_or(0);
    let ss = tp.next().and_then(Result::ok).unwrap_or(0);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return Err(bad());
    }
    let days = crate::days_from_civil(y, m as u32, d as u32);
    Ok(Some(days * 86_400 + hh * 3600 + mm * 60 + ss))
}

fn yes(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "y" | "yes" | "true" | "on" | "1"
    )
}

impl HttpTab {
    /// The HTTP profile's jar (empty with none loaded).
    pub(crate) fn jar(&self) -> &[StoredCookie] {
        self.active_env
            .and_then(|i| self.envs.get(i))
            .map_or(&[][..], |e| e.cookies.as_slice())
    }

    /// The jar's indexes in display order (domain, path, name).
    pub(crate) fn cookie_order(&self) -> Vec<usize> {
        let jar = self.jar();
        let mut order: Vec<usize> = (0..jar.len()).collect();
        order.sort_by(|&a, &b| {
            let (x, y) = (&jar[a], &jar[b]);
            (x.domain.trim_start_matches('.'), &x.path, &x.name).cmp(&(
                y.domain.trim_start_matches('.'),
                &y.path,
                &y.name,
            ))
        });
        order
    }

    /// The jar index under the cursor.
    fn cookie_at_cursor(&self) -> Option<usize> {
        self.cookie_order().get(self.cookie_view.cursor).copied()
    }

    /// `C` in the tree (or `H` / `L` onto it): the Cookies view.
    pub(crate) fn focus_cookies(&mut self) {
        self.focused = Pane::Sidebar;
        self.side_view = SideView::Cookies;
        self.cookie_view.reveal = false;
        let n = self.jar().len();
        self.cookie_view.cursor = self.cookie_view.cursor.min(n.saturating_sub(1));
        if self.active_env.is_none() {
            self.set_status(
                "no HTTP profile loaded: E picks one (the jar is the profile's)".into(),
                StatusKind::Info,
            );
        }
    }

    /// A key while the sidebar shows Cookies. `true` when it was ours.
    pub(crate) fn cookies_key(&mut self, key: KeyEvent) -> bool {
        let n = self.jar().len();
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.cookie_view.cursor = (self.cookie_view.cursor + 1).min(n.saturating_sub(1))
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.cookie_view.cursor = self.cookie_view.cursor.saturating_sub(1)
            }
            KeyCode::Char('g') | KeyCode::Home => self.cookie_view.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.cookie_view.cursor = n.saturating_sub(1),
            KeyCode::Char('v') => self.cookie_view.reveal = !self.cookie_view.reveal,
            KeyCode::Char('H') => self.cycle_side_view(false),
            KeyCode::Char('L') => self.cycle_side_view(true),
            KeyCode::Esc => {
                self.cookie_view.reveal = false;
                self.side_view = SideView::Collections;
            }
            KeyCode::Char('n') => self.open_cookie_form(None),
            KeyCode::Char('e') | KeyCode::Enter => match self.cookie_at_cursor() {
                Some(i) => self.open_cookie_form(Some(i)),
                None => {
                    self.set_status("the jar is empty: n adds a cookie".into(), StatusKind::Info)
                }
            },
            KeyCode::Char('d') => {
                if let Some(i) = self.cookie_at_cursor() {
                    let c = self.jar()[i].clone();
                    self.edit_jar(|jar| {
                        jar.remove(i);
                    });
                    self.set_status(
                        format!("cookie {} ({}) deleted", c.name, c.domain),
                        StatusKind::Info,
                    );
                }
            }
            KeyCode::Char('D') => {
                if let Some(i) = self.cookie_at_cursor() {
                    let dom = self.jar()[i]
                        .domain
                        .trim_start_matches('.')
                        .to_ascii_lowercase();
                    let before = n;
                    self.edit_jar(|jar| {
                        jar.retain(|c| c.domain.trim_start_matches('.').to_ascii_lowercase() != dom)
                    });
                    let gone = before - self.jar().len();
                    self.set_status(
                        format!("{gone} cookie(s) of {dom} deleted"),
                        StatusKind::Info,
                    );
                }
            }
            KeyCode::Char('X') => {
                if n == 0 {
                    self.set_status("the jar is empty".into(), StatusKind::Info);
                } else {
                    self.prompt = Some(Prompt::ClearJar);
                }
            }
            _ => return false,
        }
        let n = self.jar().len();
        self.cookie_view.cursor = self.cookie_view.cursor.min(n.saturating_sub(1));
        true
    }

    /// Change the HTTP profile's jar and store it (no history entry).
    pub(crate) fn edit_jar(&mut self, f: impl FnOnce(&mut Vec<StoredCookie>)) {
        let Some(idx) = self.active_env else {
            self.set_status(
                "no HTTP profile loaded: E picks one".into(),
                StatusKind::Error,
            );
            return;
        };
        if let Some(env) = self.envs.get_mut(idx) {
            f(&mut env.cookies);
        }
        if let Err(e) = self.save_env_cookies(idx) {
            self.set_status(format!("cookie jar: {e}"), StatusKind::Error);
        }
    }

    /// `y` on the clear-jar question.
    pub(crate) fn clear_jar(&mut self) {
        let n = self.jar().len();
        self.edit_jar(Vec::clear);
        self.cookie_view.cursor = 0;
        self.set_status(
            format!("cookie jar cleared ({n} cookie(s))"),
            StatusKind::Info,
        );
    }

    fn open_cookie_form(&mut self, idx: Option<usize>) {
        if self.active_env.is_none() {
            self.set_status(
                "no HTTP profile loaded: E picks one".into(),
                StatusKind::Error,
            );
            return;
        }
        let c = idx
            .and_then(|i| self.jar().get(i).cloned())
            .unwrap_or_else(|| StoredCookie {
                path: "/".into(),
                ..StoredCookie::default()
            });
        let title = match idx {
            Some(_) => format!("edit cookie {}", c.name),
            None => "new cookie".to_string(),
        };
        let form = Form::new(title, if idx.is_some() { "save" } else { "add" })
            .field("name", &c.name)
            .masked_field("value", &c.value)
            .field("domain", &c.domain)
            .field("path", &c.path)
            .field(
                "expires (UTC, empty = session)",
                &c.expires_at.map(date_time).unwrap_or_default(),
            )
            .field("secure (y/n)", if c.secure { "y" } else { "n" })
            .field("http only (y/n)", if c.http_only { "y" } else { "n" });
        self.popup = Some(Popup::Form {
            form,
            kind: FormKind::Cookie(idx),
        });
    }

    /// The cookie form's Enter: replace (or add) the cookie.
    pub(crate) fn submit_cookie(&mut self, form: &Form, idx: Option<usize>) -> Result<(), String> {
        let name = form.value(0).trim().to_string();
        if name.is_empty() || name.contains(['=', ';', ' ']) {
            return Err("a name without `=`, `;` or spaces, please".into());
        }
        let domain = form.value(2).trim().to_ascii_lowercase();
        if domain.is_empty() {
            return Err(
                "a domain, please (api.example.com, or .example.com for its subdomains)".into(),
            );
        }
        let path = match form.value(3).trim() {
            "" => "/".to_string(),
            p if p.starts_with('/') => p.to_string(),
            p => return Err(format!("path `{p}` starts with /")),
        };
        let cookie = StoredCookie {
            name: name.clone(),
            value: form.value(1).to_string(),
            domain,
            path,
            expires_at: parse_expiry(form.value(4))?,
            secure: yes(form.value(5)),
            http_only: yes(form.value(6)),
        };
        let clash = self.jar().iter().enumerate().any(|(i, c)| {
            Some(i) != idx
                && c.name == cookie.name
                && c.domain == cookie.domain
                && c.path == cookie.path
        });
        if clash {
            return Err(format!(
                "{} already has a cookie {name} on that path",
                cookie.domain
            ));
        }
        let shown = format!("{} ({})", cookie.name, cookie.domain);
        self.edit_jar(|jar| match idx {
            Some(i) if i < jar.len() => jar[i] = cookie,
            _ => jar.push(cookie),
        });
        // The cursor follows the cookie.
        if let Some(pos) = self.cookie_order().iter().position(|&i| {
            let c = &self.jar()[i];
            format!("{} ({})", c.name, c.domain) == shown
        }) {
            self.cookie_view.cursor = pos;
        }
        self.set_status(
            format!(
                "cookie {shown} {}",
                if idx.is_some() { "saved" } else { "added" }
            ),
            StatusKind::Info,
        );
        Ok(())
    }

    /// The view: the rows, the cookie under the cursor below.
    pub(crate) fn render_cookies(&self, frame: &mut Frame, area: Rect) {
        let jar = self.jar();
        let order = self.cookie_order();
        let detail_h = if jar.is_empty() {
            0
        } else {
            7u16.min(area.height / 2)
        };
        let split = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(detail_h),
            Constraint::Length(1),
        ])
        .split(area);
        let dim = Style::default().fg(Color::DarkGray);
        let now = now_secs();
        let width = area.width as usize;
        let mut lines: Vec<Line<'static>> = Vec::new();
        if jar.is_empty() {
            lines.push(Line::styled("(the jar is empty)", dim.italic()));
            lines.push(Line::styled("n adds a cookie; a response's", dim));
            lines.push(Line::styled("Set-Cookie lands here too", dim));
        }
        let h = split[0].height as usize;
        let cur = self.cookie_view.cursor.min(order.len().saturating_sub(1));
        let top = (cur + 1).saturating_sub(h.max(1));
        let dom_w = order
            .iter()
            .map(|&i| jar[i].domain.len())
            .max()
            .unwrap_or(0)
            .min(width / 2);
        for (row, &i) in order.iter().enumerate().skip(top).take(h) {
            let c = &jar[i];
            let mut dom = c.domain.clone();
            if dom.len() > dom_w {
                dom = format!("{}...", &dom[..dom_w.saturating_sub(3).min(dom.len())]);
            }
            let expired = c.is_expired(now);
            let text = format!(
                "{}{dom:<dom_w$}  {}{}",
                if row == cur { "> " } else { "  " },
                c.name,
                if expired { "  (expired)" } else { "" }
            );
            let text: String = text.chars().take(width).collect();
            let mut style = if expired { dim } else { Style::default() };
            if row == cur && self.focused == Pane::Sidebar {
                style = style.add_modifier(Modifier::REVERSED);
            }
            lines.push(Line::styled(text, style));
        }
        frame.render_widget(Paragraph::new(lines), split[0]);

        if detail_h > 0
            && let Some(&i) = order.get(cur)
        {
            let c = &jar[i];
            let value = if self.cookie_view.reveal {
                c.value.clone()
            } else if c.value.is_empty() {
                "(empty)".into()
            } else {
                format!("{MASK}  v reveals")
            };
            let expires = match c.expires_at {
                Some(t) if t <= now => format!("{} (expired)", date_time(t)),
                Some(t) => date_time(t),
                None => "session".into(),
            };
            let mut flags = Vec::new();
            if c.secure {
                flags.push("secure");
            }
            if c.http_only {
                flags.push("httponly");
            }
            let flags = if flags.is_empty() {
                "-".to_string()
            } else {
                flags.join(" ")
            };
            let row = |k: &str, v: String| {
                Line::from(vec![Span::styled(format!("{k:<8} "), dim), Span::raw(v)])
            };
            let block = Block::default()
                .borders(Borders::ALL)
                .title(format!(" {} ", c.name))
                .border_style(dim);
            let inner = block.inner(split[1]);
            frame.render_widget(block, split[1]);
            frame.render_widget(
                Paragraph::new(vec![
                    row("domain", c.domain.clone()),
                    row("path", c.path.clone()),
                    row("value", value),
                    row("expires", expires),
                    row("flags", flags),
                ]),
                inner,
            );
        }
        let env = self
            .active_env
            .and_then(|i| self.envs.get(i))
            .map_or("(none)".to_string(), |e| e.name.clone());
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("jar of http: ", dim),
                Span::styled(env, Style::default().fg(Color::LightYellow).bold()),
                Span::styled(format!("  {} cookie(s)", jar.len()), dim),
            ])),
            split[2],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_parses_and_prints() {
        assert_eq!(parse_expiry("").unwrap(), None);
        assert_eq!(parse_expiry("session").unwrap(), None);
        assert_eq!(parse_expiry("1700000000").unwrap(), Some(1_700_000_000));
        let t = parse_expiry("2026-11-01 10:30").unwrap().unwrap();
        assert_eq!(date_time(t), "2026-11-01 10:30");
        assert_eq!(
            parse_expiry("2026-11-01").unwrap().map(date_time).unwrap(),
            "2026-11-01 00:00"
        );
        assert!(parse_expiry("2026-13-01").is_err());
        assert!(parse_expiry("tomorrow").is_err());
    }
}
