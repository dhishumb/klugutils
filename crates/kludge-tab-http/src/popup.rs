//! The pass-2 popups: compact forms (a cookie, the runner's options, the
//! run report's path, an export's path) and one-list pickers (the
//! response diff's other side, codegen's language, the export format).
//! One `Option<Popup>` on the tab: it captures every key while open and
//! draws over the whole tab, last.

use crossterm::event::{KeyCode, KeyEvent};
use kludge_tab_api::{Form, FormOutcome};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

use crate::tree::TreeTarget;
use crate::{HttpTab, StatusKind};

/// What a form popup's Enter does.
pub(crate) enum FormKind {
    /// Edit (`Some(jar index)`) or add a cookie.
    Cookie(Option<usize>),
    /// The runner's options for a collection / folder run.
    RunOptions(TreeTarget),
    /// `s` in the run view: where the report goes (`.json` or JUnit XML).
    RunReport(usize),
    /// `X` in the tree, after the format: where the export goes.
    Export {
        col: usize,
        format: crate::export::Format,
    },
    /// `w`'s `paste a token...`: one masked line, the next send's bearer.
    SendToken,
}

/// The rows of the tree's `I` picker.
pub(crate) const IMPORT_ROWS: [&str; 2] = [
    "curl from the clipboard",
    "file or folder (Bruno, Postman, OpenAPI, Insomnia, HAR, curl)",
];

/// What a picker's Enter does.
pub(crate) enum PickKind {
    /// `D` on the response: diff against this source.
    Diff(Vec<crate::resp_tools::DiffSource>),
    /// `yC`: copy the request as code in this language.
    Codegen,
    /// `X` in the tree: export collection `col` in this format.
    Export(usize),
    /// `w` (URL bar / request pane): send once with this auth - row 0 as
    /// saved, then these token presets (prefixes), then `paste a token...`.
    SendAuth(Vec<String>),
    /// `I` in the tree: row 0 the curl on the clipboard (`None`: it held
    /// none), row 1 the path form.
    Import(Option<String>),
}

pub(crate) enum Popup {
    Form {
        form: Form,
        kind: FormKind,
    },
    Pick {
        title: String,
        items: Vec<String>,
        cursor: usize,
        kind: PickKind,
    },
    /// `n` (URL bar / request pane): the request's entries (8.1,
    /// `entries_picker.rs`).
    Entries(Box<crate::entries_picker::EntriesPicker>),
    /// The curl import form (8.6, `curl_import_form.rs`).
    CurlImport(Box<crate::curl_import_form::CurlImport>),
}

impl Popup {
    /// A picker over `items`.
    pub(crate) fn pick(title: impl Into<String>, items: Vec<String>, kind: PickKind) -> Self {
        Popup::Pick {
            title: title.into(),
            items,
            cursor: 0,
            kind,
        }
    }

    /// The `?` Here title.
    pub(crate) fn here_title(&self) -> &'static str {
        match self {
            Popup::Form { kind, .. } => match kind {
                FormKind::Cookie(_) => "Here: cookie form",
                FormKind::RunOptions(_) => "Here: run options",
                FormKind::RunReport(_) => "Here: save the run report",
                FormKind::Export { .. } => "Here: export path",
                FormKind::SendToken => "Here: paste a token",
            },
            Popup::Pick { kind, .. } => match kind {
                PickKind::Diff(_) => "Here: diff against",
                PickKind::Codegen => "Here: copy as code",
                PickKind::Export(_) => "Here: export format",
                PickKind::SendAuth(_) => "Here: send with auth",
                PickKind::Import(_) => "Here: import",
            },
            Popup::Entries(_) => "Here: entries",
            Popup::CurlImport(_) => "Here: import curl",
        }
    }
}

impl HttpTab {
    /// A key while a popup is open (it takes them all).
    pub(crate) fn popup_key(&mut self, key: KeyEvent) {
        if matches!(self.popup, Some(Popup::Entries(_))) {
            self.entries_key(key);
            return;
        }
        if matches!(self.popup, Some(Popup::CurlImport(_))) {
            self.curl_import_key(key);
            return;
        }
        let Some(popup) = self.popup.as_mut() else {
            return;
        };
        match popup {
            Popup::Entries(_) | Popup::CurlImport(_) => {}
            Popup::Form { form, .. } => match form.handle_key(&key) {
                FormOutcome::Continue => {}
                FormOutcome::Cancel => self.popup = None,
                FormOutcome::Submit => {
                    let Some(Popup::Form { form, kind }) = self.popup.take() else {
                        return;
                    };
                    let r = match &kind {
                        FormKind::Cookie(idx) => self.submit_cookie(&form, *idx),
                        FormKind::RunOptions(t) => self.submit_run_options(&form, t.clone()),
                        FormKind::RunReport(run) => self.submit_run_report(&form, *run),
                        FormKind::Export { col, format } => {
                            self.submit_export(&form, *col, *format)
                        }
                        FormKind::SendToken => self.submit_send_token(&form),
                    };
                    if let Err(why) = r {
                        let mut form = form;
                        form.set_status(why.clone());
                        self.set_status(why, StatusKind::Error);
                        self.popup = Some(Popup::Form { form, kind });
                    }
                }
            },
            Popup::Pick { items, cursor, .. } => {
                let n = items.len();
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => self.popup = None,
                    KeyCode::Char('j') | KeyCode::Down => {
                        *cursor = (*cursor + 1).min(n.saturating_sub(1))
                    }
                    KeyCode::Char('k') | KeyCode::Up => *cursor = cursor.saturating_sub(1),
                    KeyCode::Char('g') | KeyCode::Home => *cursor = 0,
                    KeyCode::Char('G') | KeyCode::End => *cursor = n.saturating_sub(1),
                    KeyCode::Char(c @ '1'..='9') => {
                        let i = c as usize - '1' as usize;
                        if i < n {
                            *cursor = i;
                            self.pick_chosen();
                        }
                    }
                    KeyCode::Enter | KeyCode::Char('l') => self.pick_chosen(),
                    _ => {}
                }
            }
        }
    }

    fn pick_chosen(&mut self) {
        let Some(Popup::Pick { cursor, kind, .. }) = self.popup.take() else {
            return;
        };
        match kind {
            PickKind::Diff(sources) => self.diff_against(sources, cursor),
            PickKind::Codegen => self.copy_as_code(cursor),
            PickKind::Export(col) => self.ask_export_path(col, cursor),
            PickKind::SendAuth(presets) => self.send_auth_chosen(&presets, cursor),
            PickKind::Import(curl) => self.import_chosen(curl, cursor),
        }
    }

    /// `I` in the tree: the picker - the clipboard's curl (preselected
    /// when it holds one) or a file or folder.
    pub(crate) fn open_import_picker(&mut self, curl: Option<String>) {
        let cursor = if curl.is_some() { 0 } else { 1 };
        self.popup = Some(Popup::Pick {
            title: "import".into(),
            items: IMPORT_ROWS.iter().map(|s| s.to_string()).collect(),
            cursor,
            kind: PickKind::Import(curl),
        });
    }

    /// Row `i` of the `I` picker chosen.
    fn import_chosen(&mut self, curl: Option<String>, i: usize) {
        if i == 0 {
            match curl {
                Some(text) => {
                    let fallback = self.cursor_collection_name();
                    self.open_curl_import(&text, fallback);
                }
                None => self.set_status(
                    "the clipboard holds no curl command - copy one, or pick 2 (a file or folder)"
                        .into(),
                    StatusKind::Error,
                ),
            }
        } else {
            self.start_path_import();
        }
    }

    /// `w`: the one-shot "send with auth..." picker - `as saved (<what
    /// that is>)`, each token preset the profile defines, `paste a
    /// token...`. Whatever is chosen applies to that send only.
    pub(crate) fn open_send_auth_picker(&mut self) {
        let a = self.editable_auth();
        let mut current = match &a.preset {
            Some(p) => format!("preset {p}"),
            None => a.kind.clone(),
        };
        if a.from != "request" {
            current.push_str(&format!(" from {}", a.from));
        }
        let found = self.discovered_presets();
        let mut items = vec![format!("as saved ({current})")];
        for p in &found {
            if p.name.eq_ignore_ascii_case(&p.prefix) {
                items.push(format!("preset {}", p.prefix));
            } else {
                items.push(format!("preset {} - {}", p.prefix, p.name));
            }
        }
        items.push("paste a token...".into());
        let prefixes = found.into_iter().map(|p| p.prefix).collect();
        self.popup = Some(Popup::pick(
            "send with auth (this send only, nothing saved)",
            items,
            PickKind::SendAuth(prefixes),
        ));
    }

    /// Row `i` of the `w` picker chosen.
    fn send_auth_chosen(&mut self, presets: &[String], i: usize) {
        if i == 0 {
            self.send_auth = None;
            self.send_request();
        } else if let Some(p) = presets.get(i - 1) {
            self.send_once_with(crate::request_edit::AuthOverride::Preset(p.clone()));
        } else {
            let form = Form::new("send with a token (this send only)", "send")
                .masked_field("bearer token", "");
            self.popup = Some(Popup::Form {
                form,
                kind: FormKind::SendToken,
            });
        }
    }

    /// The `paste a token...` form's Enter.
    fn submit_send_token(&mut self, form: &Form) -> Result<(), String> {
        let t = form.value(0).trim().to_string();
        if t.is_empty() {
            return Err("the token is empty".into());
        }
        if t.contains(kludge_storage::MASK) {
            return Err("the token holds ******** - paste the real one".into());
        }
        if t.contains(['\r', '\n']) {
            return Err("the token holds a line break".into());
        }
        self.send_once_with(crate::request_edit::AuthOverride::Bearer(t));
        Ok(())
    }

    /// Send the live request once with `auth` (`send_job` takes it); a
    /// send that did not start (one in flight, no URL) drops it, so it
    /// never reaches a later send.
    fn send_once_with(&mut self, auth: crate::request_edit::AuthOverride) {
        let label = auth.label();
        self.send_auth = Some(auth);
        self.send_request();
        if self.send_auth.take().is_none() && self.send_rx.is_some() {
            self.set_status(
                format!("sending with {label} (this send only, not saved)"),
                StatusKind::Info,
            );
        }
    }

    /// A paste into a form popup (its first line).
    pub(crate) fn popup_paste(&mut self, text: &str) -> bool {
        match self.popup.as_mut() {
            Some(Popup::Form { form, .. }) => {
                form.paste(text);
                true
            }
            Some(Popup::Pick { .. }) => true,
            Some(Popup::CurlImport(_)) => {
                self.curl_import_paste(text);
                true
            }
            Some(Popup::Entries(p)) => {
                if let Some(form) = p.naming_mut() {
                    form.paste(text);
                }
                true
            }
            None => false,
        }
    }

    /// The popup's keys for `hint_row` / the Here section.
    pub(crate) fn popup_hints(&self) -> Vec<(&'static str, &'static str)> {
        match &self.popup {
            Some(Popup::Form {
                kind: FormKind::SendToken,
                ..
            }) => vec![
                ("type / paste", "the token (masked)"),
                ("Enter", "send once with it"),
                ("Esc", "cancel (nothing sent)"),
            ],
            Some(Popup::Form { .. }) => vec![
                ("Tab / Down", "next field"),
                ("S-Tab / Up", "previous field"),
                ("Enter", "submit"),
                ("Esc", "cancel"),
            ],
            Some(Popup::Pick { .. }) => vec![
                ("j / k", "move"),
                ("Enter / 1-9", "choose"),
                ("Esc / q", "cancel"),
            ],
            Some(Popup::Entries(_)) => {
                kludge_tab_api::here_hints(crate::entries_picker::HTTP_ENTRIES_HERE)
            }
            Some(Popup::CurlImport(_)) => {
                kludge_tab_api::here_hints(crate::curl_import_form::CURL_IMPORT_HERE)
            }
            None => Vec::new(),
        }
    }

    /// Draw the popup over `area` (the whole tab).
    pub(crate) fn render_popup_pass2(&self, frame: &mut Frame, area: Rect) {
        match &self.popup {
            Some(Popup::Entries(p)) => self.render_entries_picker(frame, area, p),
            Some(Popup::CurlImport(ci)) => self.render_curl_import(frame, area, ci),
            Some(Popup::Form { form, .. }) => form.render(frame, area),
            Some(Popup::Pick {
                title,
                items,
                cursor,
                ..
            }) => {
                let w = (items.iter().map(|s| s.chars().count()).max().unwrap_or(10) + 8)
                    .max(title.chars().count() + 6)
                    .min(area.width as usize) as u16;
                let h = (items.len() as u16 + 3).min(area.height);
                let rect = Rect::new(
                    area.x + area.width.saturating_sub(w) / 2,
                    area.y + area.height.saturating_sub(h) / 2,
                    w,
                    h,
                );
                kludge_tab_api::overlay::clear(frame, rect);
                let block = Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" {title} "))
                    .border_style(Style::default().fg(Color::LightMagenta));
                let inner = block.inner(rect);
                frame.render_widget(block, rect);
                let room = inner.height.saturating_sub(1) as usize;
                let top = (cursor + 1).saturating_sub(room.max(1));
                let mut lines: Vec<Line<'static>> = items
                    .iter()
                    .enumerate()
                    .skip(top)
                    .take(room)
                    .map(|(i, s)| {
                        let text = if i < 9 {
                            format!(" {} {s}", i + 1)
                        } else {
                            format!("   {s}")
                        };
                        let mut line = Line::raw(text);
                        if i == *cursor {
                            line = line.style(Style::default().add_modifier(Modifier::REVERSED));
                        }
                        line
                    })
                    .collect();
                lines.push(Line::styled(
                    " j/k move  Enter or 1-9 choose  Esc cancel",
                    Style::default().fg(Color::DarkGray),
                ));
                frame.render_widget(Paragraph::new(lines), inner);
            }
            None => {}
        }
    }
}
