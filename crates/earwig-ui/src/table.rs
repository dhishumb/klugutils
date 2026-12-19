//! A sortable, filterable, searchable table over any
//! [`earwig_core::Tabular`] row type, with pause and clear.
//!
//! All sort/filter logic is in `earwig_core::table`; this only draws it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use earwig_core::table::{SortDir, Tabular};
use earwig_core::{Query, TableData, now_ms};
use egui::{Color32, RichText, Sense, TextEdit, Ui};
use egui_extras::{Column, TableBuilder};

/// How a table shows its columns and rows.
pub struct TableStyle<T: Tabular> {
    /// Initial width per column (same order as `T::columns()`); the last
    /// column takes the remaining space.
    pub widths: Vec<f32>,
    /// Optional colour for a cell.
    pub color: fn(&T, T::Column) -> Option<Color32>,
    /// Text for the details pane of the selected row.
    pub details: fn(&T) -> String,
    /// Height of the details pane.
    pub details_height: f32,
    /// What the rows are called in the status line ("connections").
    pub noun: &'static str,
}

/// Table state: rows, query, paused buffer, selection.
pub struct TableView<T: Tabular> {
    data: TableData<T>,
    query: Query<T::Column>,
    filters: HashMap<T::Column, String>,
    view: Vec<usize>,
    built_version: Option<u64>,
    built_layout: Option<u64>,
    built_query: Option<Query<T::Column>>,
    built_at: Instant,
    paused: bool,
    pending: Vec<T>,
    selected: Option<u64>,
    follow: bool,
    style: TableStyle<T>,
}

/// Rebuild at most this often while rows stream in.
const REBUILD_EVERY: Duration = Duration::from_millis(200);

impl<T: Tabular> TableView<T> {
    pub fn new(cap: usize, style: TableStyle<T>) -> Self {
        TableView {
            data: TableData::new(cap),
            query: Query::default(),
            filters: HashMap::new(),
            view: Vec::new(),
            built_version: None,
            built_layout: None,
            built_query: None,
            built_at: Instant::now(),
            paused: false,
            pending: Vec::new(),
            selected: None,
            follow: true,
            style,
        }
    }

    /// Add or update a row. While paused, rows wait until resume.
    pub fn push(&mut self, row: T) {
        if self.paused {
            self.pending.push(row);
        } else {
            self.data.upsert(row);
        }
    }

    pub fn clear(&mut self) {
        self.data.clear();
        self.pending.clear();
        self.selected = None;
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if !paused {
            for r in std::mem::take(&mut self.pending) {
                self.data.upsert(r);
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn query(&self) -> &Query<T::Column> {
        &self.query
    }

    pub fn query_mut(&mut self) -> &mut Query<T::Column> {
        &mut self.query
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Rows currently shown, in display order.
    pub fn visible(&mut self) -> Vec<&T> {
        self.rebuild(true);
        self.view.iter().map(|&i| &self.data.rows()[i]).collect()
    }

    fn rebuild(&mut self, force: bool) {
        let query_changed = self.built_query.as_ref() != Some(&self.query);
        let data_changed = self.built_version != Some(self.data.version());
        // Durations of open rows depend on the clock: refresh once a second
        // even with no new data.
        let stale = self.built_at.elapsed() >= Duration::from_secs(1);
        let due = self.built_at.elapsed() >= REBUILD_EVERY;
        // Indices shifted (clear, eviction): the old view is invalid now.
        let relaid = self.built_layout != Some(self.data.layout());
        if force
            || relaid
            || query_changed
            || (data_changed && due)
            || (stale && self.query.sort.is_some())
        {
            self.view = self.data.select(&self.query, now_ms());
            self.built_version = Some(self.data.version());
            self.built_layout = Some(self.data.layout());
            self.built_query = Some(self.query.clone());
            self.built_at = Instant::now();
        }
    }

    /// Draw the toolbar (search, pause, clear), the table, and the details
    /// of the selected row.
    pub fn show(&mut self, ui: &mut Ui, id_salt: &str) {
        self.toolbar(ui);
        ui.separator();
        // A new sort starts at the top (a followed table sits at the bottom).
        let resorted = self.query.sort.is_some()
            && (self.built_query.as_ref()).is_some_and(|q| q.sort != self.query.sort);
        self.rebuild(false);

        let details_h = if self.selected.is_some() {
            self.style.details_height.min(ui.available_height() * 0.6)
        } else {
            0.0
        };
        let avail = (ui.available_height() - details_h).max(80.0);
        let now = now_ms();
        let cols = T::columns();
        let mut toggle: Option<T::Column> = None;
        let mut clicked: Option<u64> = None;

        ui.push_id(id_salt, |ui| {
            let mut tb = TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .sense(Sense::click())
                .max_scroll_height(avail)
                .min_scrolled_height(avail.min(200.0))
                .stick_to_bottom(self.follow && self.query.sort.is_none());
            if resorted {
                tb = tb.vertical_scroll_offset(0.0);
            }
            for (i, _) in cols.iter().enumerate() {
                let col = if i + 1 == cols.len() {
                    Column::remainder().clip(true)
                } else {
                    Column::initial(self.style.widths.get(i).copied().unwrap_or(90.0))
                        .at_least(30.0)
                        .clip(true)
                };
                tb = tb.column(col);
            }
            tb.header(46.0, |mut header| {
                for &c in cols {
                    header.col(|ui| {
                        ui.vertical(|ui| {
                            let arrow = match self.query.sort {
                                Some((sc, SortDir::Asc)) if sc == c => " ▲",
                                Some((sc, SortDir::Desc)) if sc == c => " ▼",
                                _ => "",
                            };
                            let title =
                                RichText::new(format!("{}{arrow}", T::column_title(c))).strong();
                            if ui
                                .add(egui::Button::new(title).frame(false))
                                .on_hover_text("sort")
                                .clicked()
                            {
                                toggle = Some(c);
                            }
                            let f = self.filters.entry(c).or_default();
                            let r = ui.add(
                                TextEdit::singleline(f)
                                    .hint_text("filter")
                                    .desired_width(f32::INFINITY),
                            );
                            if r.changed() {
                                let text = f.clone();
                                self.query.set_filter(c, text);
                            }
                        });
                    });
                }
            })
            .body(|body| {
                let rows = self.data.rows();
                let view = &self.view;
                let selected = self.selected;
                let color = self.style.color;
                body.rows(18.0, view.len(), |mut row| {
                    let r = &rows[view[row.index()]];
                    let id = r.row_id();
                    row.set_selected(selected == Some(id));
                    for &c in cols {
                        row.col(|ui| {
                            let text = r.cell(c, now);
                            let mut rt = RichText::new(text);
                            if let Some(col) = color(r, c) {
                                rt = rt.color(col);
                            }
                            ui.add(egui::Label::new(rt).truncate().selectable(false));
                        });
                    }
                    if row.response().clicked() {
                        clicked = Some(id);
                    }
                });
            });
        });

        if let Some(c) = toggle {
            self.query.toggle_sort(c);
        }
        if let Some(id) = clicked {
            self.selected = if self.selected == Some(id) {
                None
            } else {
                Some(id)
            };
        }
        if let Some(id) = self.selected {
            ui.separator();
            match self.data.get(id) {
                Some(r) => {
                    let text = (self.style.details)(r);
                    egui::ScrollArea::vertical()
                        .id_salt((id_salt, "details"))
                        .max_height(details_h - 10.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(text).monospace()).selectable(true),
                            );
                        });
                }
                None => self.selected = None,
            }
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label("Search");
            ui.add(
                TextEdit::singleline(&mut self.query.search)
                    .hint_text("all terms, any column")
                    .desired_width(240.0),
            );
            let pause = if self.paused { "Resume" } else { "Pause" };
            if ui.button(pause).clicked() {
                let p = !self.paused;
                self.set_paused(p);
            }
            if ui.button("Clear").clicked() {
                self.clear();
            }
            if self.query.sort.is_some() && ui.button("Arrival order").clicked() {
                self.query.sort = None;
            }
            ui.checkbox(&mut self.follow, "Follow");
            let mut status = format!(
                "{} of {} {}",
                self.view.len(),
                self.data.len(),
                self.style.noun
            );
            if self.paused {
                status.push_str(&format!(" · paused, {} waiting", self.pending.len()));
            }
            ui.label(RichText::new(status).weak());
        })
        .response
        .on_hover_text("Filters: text, !text (exclude), >N <N >=N <=N =N (numbers)");
    }
}
