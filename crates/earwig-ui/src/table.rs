//! A sortable, filterable, searchable table over any
//! [`earwig_core::Tabular`] row type, with pause and clear.
//!
//! All sort/filter logic is in `earwig_core::table`; this only draws it.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use earwig_core::table::{SortDir, Tabular};
use earwig_core::{Query, TableData, now_ms};
use egui::{RichText, Sense, TextEdit, Ui};
use egui_extras::{Column, TableBuilder};

use crate::theme::Tone;

/// How a table shows its columns and rows.
pub struct TableStyle<T: Tabular> {
    /// Width per column (same order as `T::columns()`). Columns of 150 px
    /// or more shrink (to about a third, at least 110 px) when the window
    /// is too narrow; past that the table scrolls sideways. The last
    /// column takes the remaining space and this is its minimum.
    pub widths: Vec<f32>,
    /// Optional colour for a cell, by meaning (see [`Tone`]).
    pub color: fn(&T, T::Column) -> Option<Tone>,
    /// Text for the details pane of the selected row.
    pub details: fn(&T) -> String,
    /// Height of the details pane.
    pub details_height: f32,
    /// What the rows are called in the status line ("connections").
    pub noun: &'static str,
    /// Rows arrive while the table is shown (connections, logs): offer
    /// Pause, Clear, Follow and "Arrival order". False for tables filled
    /// at once (a profile's functions, the heap by type).
    pub streaming: bool,
}

/// Which cells start with a badge: its tone and how many bytes of the
/// cell's text it holds (`usize::MAX`: all of it). The rest of the text
/// follows in the cell's colour.
pub type BadgeFn<T> = fn(&T, <T as Tabular>::Column) -> Option<(Tone, usize)>;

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
    /// Columns not shown (and not filtered on).
    hidden_columns: Vec<T::Column>,
    /// Rows hidden by Clear (by id); they come back with "Show cleared",
    /// or when an update for them arrives.
    cleared: HashSet<u64>,
    /// How many stored rows `cleared` hides (as of the last rebuild).
    cleared_count: usize,
    /// Rows come from a recording: nothing new arrives.
    recorded: bool,
    /// Available width the column widths were fitted to.
    fitted_to: Option<f32>,
    badge: Option<BadgeFn<T>>,
}

/// Rebuild at most this often while rows stream in.
const REBUILD_EVERY: Duration = Duration::from_millis(200);
/// Height of the header: the title button and the filter box under it.
const HEADER_H: f32 = 46.0;
const ROW_H: f32 = 18.0;

/// Display text for a table cell: the first line of multi-line text, with
/// a note of how many lines follow (the details pane shows them all).
pub fn one_line(text: &str) -> String {
    let text = text.trim_end_matches(['\n', '\r']);
    match text.split_once('\n') {
        None => text.to_string(),
        Some((first, rest)) => {
            let more = rest.lines().count();
            format!(
                "{}  (+{more} line{})",
                first.trim_end_matches('\r'),
                if more == 1 { "" } else { "s" }
            )
        }
    }
}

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
            follow: style.streaming,
            style,
            hidden_columns: Vec::new(),
            cleared: HashSet::new(),
            cleared_count: 0,
            recorded: false,
            fitted_to: None,
            badge: None,
        }
    }

    /// Draw the start of some cells as badges (HTTP methods, status
    /// codes, log levels); see [`BadgeFn`].
    pub fn with_badges(mut self, f: BadgeFn<T>) -> Self {
        self.badge = Some(f);
        self
    }

    /// Add or update a row. While paused, rows wait until resume. A row
    /// hidden by Clear shows again when it is updated.
    pub fn push(&mut self, row: T) {
        if self.paused {
            self.pending.push(row);
        } else {
            if !self.cleared.is_empty() && self.cleared.remove(&row.row_id()) {
                self.cleared_count = self.cleared_count.saturating_sub(1);
            }
            self.data.upsert(row);
        }
    }

    /// Drop every row (and those waiting while paused).
    pub fn clear(&mut self) {
        self.data.clear();
        self.pending.clear();
        self.selected = None;
        self.cleared.clear();
        self.cleared_count = 0;
    }

    /// Hide the rows there are now (the toolbar's Clear). Nothing is
    /// lost: [`TableView::show_cleared`] brings them back.
    pub fn clear_view(&mut self) {
        self.cleared
            .extend(self.data.rows().iter().map(Tabular::row_id));
        self.cleared
            .extend(self.pending.iter().map(Tabular::row_id));
        self.cleared_count = self.data.len();
        self.selected = None;
        self.built_query = None;
    }

    /// Show the rows Clear hid.
    pub fn show_cleared(&mut self) {
        self.cleared.clear();
        self.cleared_count = 0;
        self.built_query = None;
    }

    /// Rows hidden by Clear.
    pub fn cleared_len(&self) -> usize {
        self.cleared_count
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

    /// The rows come from a recording (a reopened export, a process that
    /// has ended): no more will arrive, and an empty table says so.
    pub fn set_recorded(&mut self, recorded: bool) {
        self.recorded = recorded;
    }

    /// Leave these columns out (their filters too).
    pub fn set_hidden_columns(&mut self, cols: &[T::Column]) {
        for &c in cols {
            self.filters.remove(&c);
            self.query.set_filter(c, String::new());
            if self.query.sort.is_some_and(|(s, _)| s == c) {
                self.query.sort = None;
            }
        }
        self.hidden_columns = cols.to_vec();
    }

    pub fn query(&self) -> &Query<T::Column> {
        &self.query
    }

    pub fn query_mut(&mut self) -> &mut Query<T::Column> {
        &mut self.query
    }

    /// Changes whenever a row is added or updated.
    pub fn version(&self) -> u64 {
        self.data.version()
    }

    /// Rows stored and not hidden by Clear.
    pub fn len(&self) -> usize {
        self.data.len().saturating_sub(self.cleared_count)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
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
            if !self.cleared.is_empty() {
                let rows = self.data.rows();
                let cleared = &self.cleared;
                self.view.retain(|&i| !cleared.contains(&rows[i].row_id()));
                self.cleared_count = rows
                    .iter()
                    .filter(|r| cleared.contains(&r.row_id()))
                    .count();
            } else {
                self.cleared_count = 0;
            }
            self.built_version = Some(self.data.version());
            self.built_layout = Some(self.data.layout());
            self.built_query = Some(self.query.clone());
            self.built_at = Instant::now();
        }
    }

    /// Column widths fitted to `avail`: wide columns give up space first;
    /// returns the widths (last one is the last column's minimum) and the
    /// total width the table needs.
    fn fit_widths(&self, shown: &[usize], avail: f32, spacing: f32) -> (Vec<f32>, f32) {
        let mut widths: Vec<f32> = shown
            .iter()
            .enumerate()
            .map(|(k, &i)| {
                let default = if k + 1 == shown.len() { 80.0 } else { 90.0 };
                self.style.widths.get(i).copied().unwrap_or(default)
            })
            .collect();
        let min_of = |w: f32| {
            if w >= 150.0 {
                (w * 0.35).max(110.0).min(w)
            } else {
                w
            }
        };
        let n = widths.len();
        let total = |w: &[f32]| w.iter().sum::<f32>() + spacing * n as f32;
        let need = total(&widths);
        if need > avail && n > 1 {
            let deficit = need - avail;
            let shrinkable: f32 = widths[..n - 1].iter().map(|&w| w - min_of(w)).sum();
            if shrinkable > 0.0 {
                let k = (deficit / shrinkable).min(1.0);
                for w in &mut widths[..n - 1] {
                    *w -= (*w - min_of(*w)) * k;
                }
            }
        }
        let need = total(&widths);
        (widths, need)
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

        let all = T::columns();
        let shown: Vec<usize> = (0..all.len())
            .filter(|&i| !self.hidden_columns.contains(&all[i]))
            .collect();
        let spacing = ui.spacing().item_spacing;
        let avail_w = ui.available_width();
        let (widths, need_w) = self.fit_widths(&shown, avail_w, spacing.x);
        let scrolls_sideways = need_w > avail_w + 1.0;
        let refit = self.fitted_to.is_none_or(|w| (w - avail_w).abs() > 0.5);
        self.fitted_to = Some(avail_w);

        // Heights: header, body, horizontal scroll bar, details pane.
        let selected_row = self.selected.and_then(|id| self.data.get(id).map(|_| id));
        if selected_row.is_none() {
            self.selected = None;
        }
        let full_h = ui.available_height();
        let details_h = if selected_row.is_some() {
            self.style.details_height.min(full_h * 0.5)
        } else {
            0.0
        };
        let bar_h = if scrolls_sideways {
            ui.spacing().scroll.allocated_width() + spacing.y
        } else {
            0.0
        };
        let sep_h = if selected_row.is_some() {
            ui.spacing().item_spacing.y * 2.0 + 6.0
        } else {
            0.0
        };
        // Whole rows only, so the top row is never cut in half (the body
        // sticks to the bottom while following).
        let pitch = ROW_H + spacing.y;
        let body_room = full_h - HEADER_H - spacing.y * 2.0 - bar_h - details_h - sep_h;
        let body_h = ((body_room / pitch).floor() * pitch).max(pitch * 3.0);

        let now = now_ms();
        let visuals = ui.visuals().clone();
        let mut toggle: Option<T::Column> = None;
        let mut clicked: Option<u64> = None;

        egui::ScrollArea::horizontal()
            .id_salt((id_salt, "sideways"))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.push_id(id_salt, |ui| {
                    let mut tb = TableBuilder::new(ui)
                        .striped(true)
                        .resizable(true)
                        .sense(Sense::click())
                        .max_scroll_height(body_h)
                        .min_scrolled_height(body_h.min(pitch * 6.0))
                        .stick_to_bottom(
                            self.style.streaming && self.follow && self.query.sort.is_none(),
                        );
                    if refit {
                        tb.reset();
                    }
                    if resorted {
                        tb = tb.vertical_scroll_offset(0.0);
                    }
                    for (k, w) in widths.iter().enumerate() {
                        let col = if k + 1 == widths.len() {
                            Column::remainder().at_least(*w).clip(true)
                        } else {
                            Column::initial(*w).at_least(30.0).clip(true)
                        };
                        tb = tb.column(col);
                    }
                    tb.header(HEADER_H, |mut header| {
                        for &i in &shown {
                            let c = all[i];
                            header.col(|ui| {
                                ui.vertical(|ui| {
                                    // ⏶/⏷: in egui's default fonts (▲/▼ are not).
                                    let arrow = match self.query.sort {
                                        Some((sc, SortDir::Asc)) if sc == c => " \u{23F6}",
                                        Some((sc, SortDir::Desc)) if sc == c => " \u{23F7}",
                                        _ => "",
                                    };
                                    let title =
                                        RichText::new(format!("{}{arrow}", T::column_title(c)))
                                            .strong();
                                    if ui
                                        .add(egui::Button::new(title).frame(false))
                                        .on_hover_text("sort (click again to reverse)")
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
                        let badge = self.badge;
                        body.rows(ROW_H, view.len(), |mut row| {
                            let r = &rows[view[row.index()]];
                            let id = r.row_id();
                            let is_sel = selected == Some(id);
                            row.set_selected(is_sel);
                            for &i in &shown {
                                let c = all[i];
                                row.col(|ui| {
                                    let text = one_line(&r.cell(c, now));
                                    let paint = |t: &str| {
                                        let mut rt = RichText::new(t);
                                        if let Some(tone) = color(r, c) {
                                            rt = rt.color(if is_sel {
                                                tone.color_selected(&visuals)
                                            } else {
                                                tone.color(&visuals)
                                            });
                                        }
                                        rt
                                    };
                                    match badge.and_then(|b| b(r, c)) {
                                        Some((tone, n)) if !text.is_empty() => {
                                            // One label (its text stays whole for
                                            // search and accessibility); the badge is
                                            // a tinted background behind its start.
                                            let job = crate::badge::badge_job(
                                                ui,
                                                &text,
                                                n,
                                                tone,
                                                color(r, c),
                                                is_sel,
                                            );
                                            ui.add(
                                                egui::Label::new(job).truncate().selectable(false),
                                            );
                                        }
                                        _ => {
                                            ui.add(
                                                egui::Label::new(paint(&text))
                                                    .truncate()
                                                    .selectable(false),
                                            );
                                        }
                                    }
                                });
                            }
                            if row.response().clicked() {
                                clicked = Some(id);
                            }
                        });
                    });
                });
            });

        if self.view.is_empty() {
            self.empty_message(ui);
        }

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
        if let Some(id) = self.selected
            && let Some(r) = self.data.get(id)
        {
            ui.separator();
            let text = (self.style.details)(r);
            egui::ScrollArea::vertical()
                .id_salt((id_salt, "details"))
                // Whatever the body left (it keeps whole rows only).
                .max_height((ui.available_height() - 4.0).max(details_h - 4.0).max(40.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).monospace()).selectable(true));
                });
        }
    }

    fn empty_message(&self, ui: &mut Ui) {
        let noun = self.style.noun;
        let text = if self.data.is_empty() || self.is_empty() && self.cleared_count == 0 {
            if self.recorded {
                format!("No {noun} were recorded in this session.")
            } else if self.paused {
                format!("No {noun} yet (paused).")
            } else {
                format!("No {noun} yet.")
            }
        } else if self.is_empty() {
            format!("All {noun} are cleared. \"Show cleared\" brings them back.")
        } else {
            format!("No {noun} match the search and column filters.")
        };
        ui.add_space(12.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(text).weak());
        });
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Search").on_hover_text(
                "Filters under the headers: text, !text (exclude), >N <N >=N <=N =N (numbers)",
            );
            ui.add(
                TextEdit::singleline(&mut self.query.search)
                    .hint_text("all terms, any column")
                    .desired_width((ui.available_width() * 0.4).clamp(120.0, 240.0)),
            );
            if self.style.streaming {
                let pause = if self.paused { "Resume" } else { "Pause" };
                if ui
                    .button(pause)
                    .on_hover_text("hold new rows back (they wait until Resume)")
                    .clicked()
                {
                    let p = !self.paused;
                    self.set_paused(p);
                }
                if ui
                    .add_enabled(!self.is_empty(), egui::Button::new("Clear"))
                    .on_hover_text("hide the rows there are now (nothing is deleted)")
                    .clicked()
                {
                    self.clear_view();
                }
                if self.cleared_count > 0 && ui.button("Show cleared").clicked() {
                    self.show_cleared();
                }
                if self.query.sort.is_some() && ui.button("Arrival order").clicked() {
                    self.query.sort = None;
                }
                ui.checkbox(&mut self.follow, "Follow")
                    .on_hover_text("keep the newest rows in view");
            }
            let mut status = format!("{} of {} {}", self.view.len(), self.len(), self.style.noun);
            if self.paused {
                status.push_str(&format!(" · paused, {} waiting", self.pending.len()));
            }
            if self.cleared_count > 0 {
                status.push_str(&format!(" · {} cleared", self.cleared_count));
            }
            // Whole, never broken across lines: the wrapped toolbar moves it
            // to the next line instead.
            ui.add(egui::Label::new(RichText::new(status).weak()).extend());
        });
    }
}
