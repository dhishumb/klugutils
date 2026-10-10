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
}

/// What a picker's Enter does.
pub(crate) enum PickKind {
    /// `D` on the response: diff against this source.
    Diff(Vec<crate::resp_tools::DiffSource>),
    /// `yC`: copy the request as code in this language.
    Codegen,
    /// `X` in the tree: export collection `col` in this format.
    Export(usize),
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
            },
            Popup::Pick { kind, .. } => match kind {
                PickKind::Diff(_) => "Here: diff against",
                PickKind::Codegen => "Here: copy as code",
                PickKind::Export(_) => "Here: export format",
            },
        }
    }
}

impl HttpTab {
    /// A key while a popup is open (it takes them all).
    pub(crate) fn popup_key(&mut self, key: KeyEvent) {
        let Some(popup) = self.popup.as_mut() else {
            return;
        };
        match popup {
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
            None => false,
        }
    }

    /// The popup's keys for `hint_row` / the Here section.
    pub(crate) fn popup_hints(&self) -> Vec<(&'static str, &'static str)> {
        match &self.popup {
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
            None => Vec::new(),
        }
    }

    /// Draw the popup over `area` (the whole tab).
    pub(crate) fn render_popup_pass2(&self, frame: &mut Frame, area: Rect) {
        match &self.popup {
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
