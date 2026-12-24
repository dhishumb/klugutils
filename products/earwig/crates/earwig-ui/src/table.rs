//! A sortable, filterable, searchable table over any
//! [`earwig_core::Tabular`] row type, with pause and clear.
//!
//! All sort/filter logic is in `earwig_core::table`; this only draws it.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use earwig_core::table::{SortDir, Tabular};
use earwig_core::{Millis, Query, TableData, now_ms};
use egui::{RichText, Sense, TextEdit, Ui};
use egui_extras::{Column, TableBuilder};

use crate::theme::Tone;

/// How a table shows its columns and rows.
pub struct TableStyle<T: Tabular> {
    /// Width per column (same order as `T::columns()`). When the window
    /// is too narrow, low-priority columns hide first (see
    /// [`TableView::with_priorities`]), then columns of 150 px or more
    /// shrink (to about a third, at least 110 px; see
    /// [`TableView::with_min_widths`]); past that the table scrolls
    /// sideways. The last column takes the remaining space and this is its
    /// minimum.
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

/// A cell's hover text, when it has more to say than fits (the full AWS
/// error code and message behind `400 ConditionalCheckFailed`).
pub type HoverFn<T> = fn(&T, <T as Tabular>::Column) -> Option<String>;

/// The column that holds a row's time, and the time it shows (for
/// [`TableView::set_relative_time`]).
pub type TimeFn<T> = (<T as Tabular>::Column, fn(&T) -> Millis);

/// Draws the selected row's details in their room, instead of the
/// style's text (see [`TableView::show_with`]).
pub type PaneFn<'a, T> = &'a mut dyn FnMut(&mut Ui, &T);

/// What the keys do to whichever table a tab shows, whatever its rows.
pub trait KeyTable {
    fn move_selection(&mut self, by: isize) -> bool;
    fn select_end(&mut self, last: bool) -> bool;
    fn half_page(&self) -> isize;
    fn open_details(&mut self) -> bool;
    fn focus_search(&mut self);
    fn has_filter(&self) -> bool;
    fn back(&mut self) -> Option<&'static str>;
    /// Close the selected row's details, when open (`q`).
    fn close_details(&mut self) -> bool;
    fn newest_undo(&self) -> u64;
    /// The selected row as its details pane shows it.
    fn selected_details(&self) -> Option<String>;
}

impl<T: Tabular> KeyTable for TableView<T> {
    fn move_selection(&mut self, by: isize) -> bool {
        TableView::move_selection(self, by)
    }
    fn select_end(&mut self, last: bool) -> bool {
        TableView::select_end(self, last)
    }
    fn half_page(&self) -> isize {
        TableView::half_page(self)
    }
    fn open_details(&mut self) -> bool {
        TableView::open_details(self)
    }
    fn focus_search(&mut self) {
        TableView::focus_search(self)
    }
    fn has_filter(&self) -> bool {
        TableView::has_filter(self)
    }
    fn back(&mut self) -> Option<&'static str> {
        TableView::back(self)
    }
    fn close_details(&mut self) -> bool {
        TableView::close_details(self)
    }
    fn newest_undo(&self) -> u64 {
        TableView::newest_undo(self)
    }
    fn selected_details(&self) -> Option<String> {
        self.selected_row().map(|r| (self.style.details)(r))
    }
}

/// `12s ago`, `3m ago`, `2h ago`, `4d ago` (a time after `now`, a
/// clock's jitter, reads `0s ago`).
pub fn ago(now: Millis, t: Millis) -> String {
    let s = now.saturating_sub(t) / 1000;
    match s {
        0..=59 => format!("{s}s ago"),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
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
    /// Rows that arrived while paused, deduplicated by id and bounded
    /// like the table (a table left paused for days).
    pending: TableData<T>,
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
    hover: Option<HoverFn<T>>,
    /// Per column (as `T::columns()`): 0 never hides; when the window is
    /// too narrow the highest number hides first. Empty: none hide.
    priority: Vec<u8>,
    /// Per column: how narrow it may get before the table scrolls
    /// sideways (0: the default rule).
    min_widths: Vec<f32>,
    /// Columns the user turned off in the Columns menu.
    user_hidden: HashSet<T::Column>,
    /// Columns the user turned on in the Columns menu: never auto-hidden.
    forced: HashSet<T::Column>,
    /// Columns hidden to fit the window in the last frame.
    auto_hidden: Vec<T::Column>,
    /// Follow was turned off by selecting a row; deselecting turns it back
    /// on.
    follow_held: bool,
    /// Vertical offset to apply next frame (the pinned scroll bar).
    pending_vscroll: Option<f32>,
    /// Where the pinned vertical scroll bar was drawn (sideways scroll).
    vbar: Option<egui::Rect>,
    /// A row was just selected: bring it into view next frame (the
    /// details pane takes room from the bottom).
    reveal_selected: bool,
    /// The selected row's details are shown. A click opens them with the
    /// selection; the keys move the selection and open or close them.
    details_open: bool,
    /// When the details were opened and the filter last set
    /// ([`crate::keys::tick`]): Esc undoes the newest first.
    details_at: u64,
    filter_at: u64,
    /// Put the keyboard in the search box next frame (`/`).
    focus_search: bool,
    /// Whole rows the body showed in the last frame (half of it is
    /// ctrl+d's step).
    page_rows: usize,
    /// The time column, shown as `12s ago` while `relative_time`.
    time: Option<TimeFn<T>>,
    relative_time: bool,
    /// `dd` / `dD` remove this table's rows for good (Traffic, AWS): the
    /// Clear button's hover says so.
    removable: bool,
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
            pending: TableData::new(cap),
            selected: None,
            follow: style.streaming,
            style,
            hidden_columns: Vec::new(),
            cleared: HashSet::new(),
            cleared_count: 0,
            recorded: false,
            fitted_to: None,
            badge: None,
            hover: None,
            priority: Vec::new(),
            min_widths: Vec::new(),
            user_hidden: HashSet::new(),
            forced: HashSet::new(),
            auto_hidden: Vec::new(),
            follow_held: false,
            pending_vscroll: None,
            vbar: None,
            reveal_selected: false,
            details_open: false,
            details_at: 0,
            filter_at: 0,
            focus_search: false,
            page_rows: 20,
            time: None,
            relative_time: false,
            removable: false,
        }
    }

    /// Rows of this table can be removed for good (`dd`, `dD`).
    pub fn with_removal(mut self) -> Self {
        self.removable = true;
        self
    }

    /// Which column holds the row's time, and how to read it, so the
    /// table can show it as `12s ago` ([`TableView::set_relative_time`]).
    pub fn with_time(mut self, t: TimeFn<T>) -> Self {
        self.time = Some(t);
        self
    }

    /// Show the time column as `12s ago` (true) or as the clock.
    pub fn set_relative_time(&mut self, relative: bool) {
        self.relative_time = relative;
    }

    /// Hover text for cells (see [`HoverFn`]).
    pub fn with_hover(mut self, f: HoverFn<T>) -> Self {
        self.hover = Some(f);
        self
    }

    /// Which columns give way when the window is too narrow, per column
    /// in `T::columns()` order: 0 stays, higher numbers hide first. Hidden
    /// columns are listed in the toolbar's Columns menu, where they can be
    /// turned back on (the table then scrolls sideways).
    pub fn with_priorities(mut self, p: &[u8]) -> Self {
        self.priority = p.to_vec();
        self
    }

    /// How narrow each column may get before the table hides or scrolls
    /// (`T::columns()` order; 0 keeps the default rule).
    pub fn with_min_widths(mut self, w: &[f32]) -> Self {
        self.min_widths = w.to_vec();
        self
    }

    /// Columns hidden to fit the window (as of the last frame drawn).
    pub fn auto_hidden(&self) -> &[T::Column] {
        &self.auto_hidden
    }

    /// Show or hide a column, as the Columns menu does. A column shown
    /// this way is never hidden to fit.
    pub fn set_column_shown(&mut self, col: T::Column, shown: bool) {
        if shown {
            self.user_hidden.remove(&col);
            self.forced.insert(col);
        } else {
            self.user_hidden.insert(col);
            self.forced.remove(&col);
            self.filters.remove(&col);
            self.query.set_filter(col, String::new());
        }
    }

    /// Whether new rows keep the view at the bottom.
    pub fn is_following(&self) -> bool {
        self.follow
    }

    /// The selected row's id.
    pub fn selected(&self) -> Option<u64> {
        self.selected
    }

    /// Select a row (or none), as a click does: its details open;
    /// selecting stops Follow so the row stays in view; clearing the
    /// selection resumes it.
    pub fn select(&mut self, id: Option<u64>) {
        self.set_selected(id);
        self.details_open = id.is_some();
        if id.is_some() {
            self.details_at = crate::keys::tick();
        }
    }

    /// Whether the selected row's details are shown.
    pub fn details_open(&self) -> bool {
        self.details_open && self.selected.is_some()
    }

    /// Every row held, in arrival order (filtered out or not).
    pub fn rows(&self) -> &[T] {
        self.data.rows()
    }

    /// The row `id`, when it is held.
    pub fn row(&self, id: u64) -> Option<&T> {
        self.data.get(id)
    }

    /// The selected row.
    pub fn selected_row(&self) -> Option<&T> {
        self.selected.and_then(|id| self.data.get(id))
    }

    /// Move the selection `by` rows in the order shown (from none: the
    /// first row going down, the last going up), keeping the details
    /// open or closed. False when there are no rows.
    pub fn move_selection(&mut self, by: isize) -> bool {
        self.rebuild(true);
        let n = self.view.len();
        if n == 0 {
            return false;
        }
        let rows = self.data.rows();
        let at = self
            .selected
            .and_then(|id| self.view.iter().position(|&i| rows[i].row_id() == id));
        let to = match at {
            Some(k) => (k as isize).saturating_add(by).clamp(0, n as isize - 1) as usize,
            None if by >= 0 => 0,
            None => n - 1,
        };
        let id = rows[self.view[to]].row_id();
        self.set_selected(Some(id));
        true
    }

    /// The first row shown (`last` false) or the last.
    pub fn select_end(&mut self, last: bool) -> bool {
        self.move_selection(if last { isize::MAX } else { isize::MIN })
    }

    /// Half the rows the body shows (ctrl+d's step).
    pub fn half_page(&self) -> isize {
        (self.page_rows / 2).max(1) as isize
    }

    /// Open the selected row's details (the first row's when none is
    /// selected). False when there are no rows.
    pub fn open_details(&mut self) -> bool {
        if self.selected_row().is_none() && !self.move_selection(1) {
            return false;
        }
        self.details_open = true;
        self.details_at = crate::keys::tick();
        self.reveal_selected = true;
        true
    }

    /// Put the keyboard in the search box (next frame).
    pub fn focus_search(&mut self) {
        self.focus_search = true;
    }

    /// Whether the search box or a column filter holds text.
    pub fn has_filter(&self) -> bool {
        !self.query.search.trim().is_empty() || self.filters.values().any(|f| !f.is_empty())
    }

    /// Empty the search box and every column filter.
    pub fn clear_filters(&mut self) {
        self.query.search.clear();
        let cols: Vec<T::Column> = self.filters.keys().copied().collect();
        for c in cols {
            self.query.set_filter(c, String::new());
        }
        self.filters.clear();
    }

    /// Close the selected row's details, when they are open (the
    /// selection and the filter stay).
    pub fn close_details(&mut self) -> bool {
        let open = self.details_open();
        self.details_open = false;
        open
    }

    /// Esc: close the details or clear the filter, whichever was done
    /// last; with neither, drop the selection. Says what it did (`None`:
    /// nothing to undo).
    pub fn back(&mut self) -> Option<&'static str> {
        let details = self.details_open();
        let filter = self.has_filter();
        if details && (!filter || self.details_at >= self.filter_at) {
            self.details_open = false;
            return Some("details closed");
        }
        if filter {
            self.clear_filters();
            return Some("filter cleared");
        }
        if self.selected.is_some() {
            self.set_selected(None);
            return Some("selection cleared");
        }
        None
    }

    /// When the newest thing [`TableView::back`] would undo was done
    /// (0: nothing, or only a selection), to order Esc across the window.
    pub fn newest_undo(&self) -> u64 {
        let mut t = 0;
        if self.details_open() {
            t = t.max(self.details_at);
        }
        if self.has_filter() {
            t = t.max(self.filter_at);
        }
        t
    }

    fn set_selected(&mut self, id: Option<u64>) {
        self.selected = id;
        self.reveal_selected = id.is_some();
        if id.is_some() {
            if self.follow && self.style.streaming {
                self.follow = false;
                self.follow_held = true;
            }
        } else if self.follow_held {
            self.follow = true;
            self.follow_held = false;
        }
    }

    /// Where the vertical scroll bar was drawn when the table scrolled
    /// sideways (kept at the visible right edge). For tests.
    #[doc(hidden)]
    pub fn pinned_scrollbar(&self) -> Option<egui::Rect> {
        self.vbar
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
            self.pending.upsert(row);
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

    /// Remove these rows for good (`dd`, `dD`): their memory goes, the
    /// selection with them. Returns how many went.
    pub fn remove_rows(&mut self, ids: &HashSet<u64>) -> usize {
        let n = self.data.remove(ids) + self.pending.remove(ids);
        self.cleared.retain(|id| !ids.contains(id));
        if self.selected.is_some_and(|s| ids.contains(&s)) {
            self.set_selected(None);
            self.details_open = false;
        }
        self.built_query = None;
        n
    }

    /// The row after `id` in the order shown (else the one before): where
    /// the selection goes when `id` is removed.
    pub fn neighbour(&mut self, id: u64) -> Option<u64> {
        self.rebuild(true);
        let rows = self.data.rows();
        let at = self.view.iter().position(|&i| rows[i].row_id() == id)?;
        self.view
            .get(at + 1)
            .or_else(|| at.checked_sub(1).and_then(|b| self.view.get(b)))
            .map(|&i| rows[i].row_id())
    }

    /// Hide the rows there are now (the toolbar's Clear). Nothing is
    /// lost: [`TableView::show_cleared`] brings them back.
    pub fn clear_view(&mut self) {
        // Every row there is now: ids of rows since dropped go.
        self.cleared.clear();
        self.cleared
            .extend(self.data.rows().iter().map(Tabular::row_id));
        self.cleared
            .extend(self.pending.rows().iter().map(Tabular::row_id));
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
            for r in self.take_pending() {
                self.data.upsert(r);
            }
        }
    }

    fn take_pending(&mut self) -> Vec<T> {
        let cap = self.pending.cap();
        std::mem::replace(&mut self.pending, TableData::new(cap))
            .rows()
            .to_vec()
    }

    /// Let go of the rows nobody has updated since `before_ms` (a table
    /// that runs for days, such as the shared proxy's); returns how many
    /// went. The status line counts them with the other dropped rows.
    pub fn expire(&mut self, before_ms: earwig_core::Millis) -> usize {
        self.pending.expire(before_ms) + self.data.expire(before_ms)
    }

    /// Rows the table's bounds let go of (its row cap, its byte budget,
    /// a day unused).
    pub fn dropped(&self) -> u64 {
        self.data.dropped() + self.pending.dropped()
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// The rows come from a recording (a reopened export, a process that
    /// has ended): no more will arrive, and an empty table says so.
    pub fn set_recorded(&mut self, recorded: bool) {
        self.recorded = recorded;
        if recorded {
            // Nothing arrives: Pause and Follow mean nothing.
            self.paused = false;
            for r in self.take_pending() {
                self.data.upsert(r);
            }
            self.follow = false;
            self.follow_held = false;
        }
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

    /// What the stored rows hold, in bytes (hidden ones included).
    pub fn bytes(&self) -> usize {
        self.data.bytes()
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
                // Ids of rows the bounds have dropped since: forget them.
                if self.cleared.len() > self.cleared_count + self.pending.len() {
                    let (data, pending) = (&self.data, &self.pending);
                    self.cleared
                        .retain(|id| data.get(*id).is_some() || pending.get(*id).is_some());
                }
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
        let mins: Vec<f32> = shown
            .iter()
            .zip(&widths)
            .map(|(&i, &w)| self.min_width(i, w))
            .collect();
        let n = widths.len();
        let total = |w: &[f32]| w.iter().sum::<f32>() + spacing * n as f32;
        let need = total(&widths);
        if need > avail && n > 1 {
            // Every column gives up room down to its minimum (the last one
            // is the remainder: this is the least it gets).
            let deficit = need - avail;
            let shrinkable: f32 = (0..n).map(|k| widths[k] - mins[k]).sum();
            if shrinkable > 0.0 {
                let k = (deficit / shrinkable).min(1.0);
                for j in 0..n {
                    widths[j] -= (widths[j] - mins[j]) * k;
                }
            }
        }
        let need = total(&widths);
        (widths, need)
    }

    /// How narrow column `i` (preferred width `w`) may get.
    fn min_width(&self, i: usize, w: f32) -> f32 {
        match self.min_widths.get(i) {
            Some(&m) if m > 0.0 => m.min(w),
            _ if w >= 150.0 => (w * 0.35).max(110.0).min(w),
            _ => w,
        }
    }

    /// The columns to draw in `avail` px: every column not hidden, less
    /// the low-priority ones that do not fit (see
    /// [`TableView::with_priorities`]). Wide columns are allowed to shrink
    /// to about 60% before anything hides, and to their minimum after.
    fn fit_columns(&mut self, avail: f32, spacing: f32) -> Vec<usize> {
        let all = T::columns();
        let mut shown: Vec<usize> = (0..all.len())
            .filter(|&i| {
                !self.hidden_columns.contains(&all[i]) && !self.user_hidden.contains(&all[i])
            })
            .collect();
        self.auto_hidden.clear();
        if self.priority.is_empty() {
            return shown;
        }
        let width = |i: usize| self.style.widths.get(i).copied().unwrap_or(90.0);
        loop {
            let n = shown.len();
            let comfortable: f32 = shown
                .iter()
                .map(|&i| {
                    let w = width(i);
                    self.min_width(i, w).max(w * 0.6)
                })
                .sum::<f32>()
                + spacing * n as f32;
            if comfortable <= avail {
                break;
            }
            let victim = shown
                .iter()
                .enumerate()
                .filter(|&(_, &i)| {
                    self.priority.get(i).copied().unwrap_or(0) > 0 && !self.forced.contains(&all[i])
                })
                .max_by_key(|&(k, &i)| (self.priority[i], k))
                .map(|(k, _)| k);
            match victim {
                Some(k) => {
                    let i = shown.remove(k);
                    self.auto_hidden.push(all[i]);
                }
                None => break,
            }
        }
        shown
    }

    /// Draw the toolbar (search, pause, clear), the table, and the details
    /// of the selected row.
    pub fn show(&mut self, ui: &mut Ui, id_salt: &str) {
        self.show_with(ui, id_salt, None);
    }

    /// [`TableView::show`], with the selected row's details drawn by
    /// `pane` (in the room the details have) rather than as the style's
    /// text: the Traffic table's panes.
    pub fn show_with(&mut self, ui: &mut Ui, id_salt: &str, pane: Option<PaneFn<'_, T>>) {
        let all = T::columns();
        let spacing = ui.spacing().item_spacing;
        let avail_w = ui.available_width();
        let shown = self.fit_columns(avail_w, spacing.x);
        self.toolbar(ui);
        ui.separator();
        // A new sort starts at the top (a followed table sits at the bottom).
        let resorted = self.query.sort.is_some()
            && (self.built_query.as_ref()).is_some_and(|q| q.sort != self.query.sort);
        self.rebuild(false);

        let avail_w = ui.available_width();
        let (widths, need_w) = self.fit_widths(&shown, avail_w, spacing.x);
        let scrolls_sideways = need_w > avail_w + 1.0;
        // Refit on a new width and when the set of columns changes.
        let fit_key = avail_w + shown.len() as f32 * 10_000.0;
        let refit = self.fitted_to.is_none_or(|w| (w - fit_key).abs() > 0.5);
        self.fitted_to = Some(fit_key);

        // Heights: header, body, horizontal scroll bar, details pane.
        if self.selected.is_some_and(|id| self.data.get(id).is_none()) {
            self.selected = None;
        }
        let selected_row = self.selected.filter(|_| self.details_open);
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
        self.page_rows = (body_h / pitch).round().max(1.0) as usize;

        let now = now_ms();
        let visuals = ui.visuals().clone();
        let mut toggle: Option<T::Column> = None;
        let mut clicked: Option<u64> = None;
        let mut body_out: Option<(f32, f32, egui::Rect)> = None;
        let pending_vscroll = self.pending_vscroll.take();
        let reveal = if std::mem::take(&mut self.reveal_selected) {
            let rows = self.data.rows();
            self.selected
                .and_then(|id| self.view.iter().position(|&i| rows[i].row_id() == id))
        } else {
            None
        };

        let outer = egui::ScrollArea::horizontal()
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
                    } else if let Some(y) = pending_vscroll {
                        tb = tb.vertical_scroll_offset(y);
                    } else if let Some(k) = reveal {
                        tb = tb.scroll_to_row(k, None);
                    }
                    if scrolls_sideways {
                        // Its own bar sits at the table's right edge, out of
                        // view: one pinned to the visible edge is drawn below.
                        tb = tb.scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                        );
                    }
                    for (k, w) in widths.iter().enumerate() {
                        let col = if k + 1 == widths.len() {
                            Column::remainder().at_least(*w).clip(true)
                        } else {
                            Column::initial(*w).at_least(30.0).clip(true)
                        };
                        tb = tb.column(col);
                    }
                    let out = tb
                        .header(HEADER_H, |mut header| {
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
                                            if !text.is_empty() {
                                                self.filter_at = crate::keys::tick();
                                            }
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
                            let hover = self.hover;
                            let time = self.time.filter(|_| self.relative_time);
                            body.rows(ROW_H, view.len(), |mut row| {
                                let r = &rows[view[row.index()]];
                                let id = r.row_id();
                                let is_sel = selected == Some(id);
                                row.set_selected(is_sel);
                                for &i in &shown {
                                    let c = all[i];
                                    row.col(|ui| {
                                        let text = match time {
                                            Some((tc, at)) if tc == c => ago(now, at(r)),
                                            _ => one_line(&r.cell(c, now)),
                                        };
                                        let tip = hover.and_then(|h| h(r, c));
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
                                                let r = ui.add(
                                                    egui::Label::new(job)
                                                        .truncate()
                                                        .selectable(false),
                                                );
                                                if let Some(t) = tip {
                                                    r.on_hover_text(t);
                                                }
                                            }
                                            _ => {
                                                let r = ui.add(
                                                    egui::Label::new(paint(&text))
                                                        .truncate()
                                                        .selectable(false),
                                                );
                                                if let Some(t) = tip {
                                                    r.on_hover_text(t);
                                                }
                                            }
                                        }
                                    });
                                }
                                if row.response().clicked() {
                                    clicked = Some(id);
                                }
                            });
                        });
                    body_out = Some((out.state.offset.y, out.content_size.y, out.inner_rect));
                });
            });
        self.vbar = None;
        if scrolls_sideways && let Some((offset, content_h, body)) = body_out {
            self.pinned_vbar(ui, id_salt, outer.inner_rect, offset, content_h, body);
        }

        if self.view.is_empty() {
            self.empty_message(ui);
        }

        if let Some(c) = toggle {
            self.query.toggle_sort(c);
        }
        if let Some(id) = clicked {
            // Selecting a row stops Follow, so the row stays in view;
            // deselecting it resumes. A row the keys selected with its
            // details closed opens them.
            self.select(if self.selected == Some(id) && self.details_open {
                None
            } else {
                Some(id)
            });
        }
        if let Some(id) = self.selected.filter(|_| self.details_open)
            && let Some(r) = self.data.get(id)
        {
            ui.separator();
            // Whatever the body left (it keeps whole rows only).
            let room = (ui.available_height() - 4.0).max(details_h - 4.0).max(40.0);
            match pane {
                Some(pane) => {
                    let w = ui.available_width();
                    ui.allocate_ui(egui::vec2(w, room), |ui| {
                        ui.set_max_height(room);
                        pane(ui, r);
                    });
                }
                None => {
                    let text = (self.style.details)(r);
                    egui::ScrollArea::vertical()
                        .id_salt((id_salt, "details"))
                        .max_height(room)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(text).monospace()).selectable(true),
                            );
                        });
                }
            }
        }
    }

    /// The vertical scroll bar at the visible right edge of a table that
    /// scrolls sideways (the table's own would be past the edge). Dragging
    /// or clicking it scrolls; scrolling up stops Follow.
    fn pinned_vbar(
        &mut self,
        ui: &mut Ui,
        id_salt: &str,
        viewport: egui::Rect,
        offset: f32,
        content_h: f32,
        body: egui::Rect,
    ) {
        let view_h = body.height();
        if content_h <= view_h + 1.0 {
            return;
        }
        let w = ui.spacing().scroll.bar_width.max(6.0);
        let track = egui::Rect::from_min_max(
            egui::pos2(viewport.right() - w - 2.0, body.top()),
            egui::pos2(viewport.right() - 2.0, body.bottom()),
        );
        let max_off = content_h - view_h;
        let thumb_h = (track.height() * view_h / content_h).clamp(18.0, track.height());
        let room = (track.height() - thumb_h).max(1.0);
        let resp = ui.interact(
            track,
            ui.id().with((id_salt, "pinned-vbar")),
            Sense::click_and_drag(),
        );
        if (resp.dragged() || resp.clicked())
            && let Some(p) = resp.interact_pointer_pos()
        {
            let t = ((p.y - track.top() - thumb_h / 2.0) / room).clamp(0.0, 1.0);
            self.pending_vscroll = Some(t * max_off);
            if t < 0.999 && self.follow {
                self.follow = false;
            }
            ui.ctx().request_repaint();
        }
        let t = (offset / max_off).clamp(0.0, 1.0);
        let thumb = egui::Rect::from_min_size(
            egui::pos2(track.left(), track.top() + t * room),
            egui::vec2(w, thumb_h),
        );
        let v = ui.visuals();
        let fill = if resp.dragged() {
            v.widgets.active.bg_fill
        } else if resp.hovered() {
            v.widgets.hovered.bg_fill
        } else {
            v.widgets.inactive.bg_fill
        };
        let p = ui.painter();
        p.rect_filled(track, w / 2.0, v.extreme_bg_color.gamma_multiply(0.6));
        p.rect_filled(thumb, w / 2.0, fill);
        self.vbar = Some(track);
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

    /// The Columns menu: every column with a checkbox; says how many are
    /// hidden to fit the window.
    fn columns_menu(&mut self, ui: &mut Ui) {
        let all = T::columns();
        let choosable: Vec<T::Column> = all
            .iter()
            .copied()
            .filter(|c| !self.hidden_columns.contains(c))
            .collect();
        let off = self.user_hidden.len() + self.auto_hidden.len();
        if self.priority.is_empty() && self.user_hidden.is_empty() || choosable.len() < 2 {
            return;
        }
        let label = if off > 0 {
            format!("Columns ({off} hidden)")
        } else {
            "Columns".to_string()
        };
        let hint = if self.auto_hidden.is_empty() {
            "show or hide columns".to_string()
        } else {
            format!(
                "hidden to fit the window: {}. Tick one to show it (the table then scrolls \
                 sideways), or widen the window.",
                self.auto_hidden
                    .iter()
                    .map(|c| T::column_title(*c))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let r = ui.menu_button(label, |ui| {
            for c in &choosable {
                let auto = self.auto_hidden.contains(c);
                let mut on = !self.user_hidden.contains(c) && !auto;
                let title = if auto {
                    format!("{} (hidden to fit)", T::column_title(*c))
                } else {
                    T::column_title(*c).to_string()
                };
                if ui.checkbox(&mut on, title).changed() {
                    self.set_column_shown(*c, on);
                }
            }
        });
        r.response.on_hover_text(hint);
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Search").on_hover_text(
                "Filters under the headers: text, !text (exclude), >N <N >=N <=N =N (numbers)",
            );
            let r = ui.add(
                TextEdit::singleline(&mut self.query.search)
                    .hint_text("all terms, any column")
                    .desired_width((ui.available_width() * 0.4).clamp(120.0, 240.0)),
            );
            if std::mem::take(&mut self.focus_search) {
                r.request_focus();
            }
            if r.changed() && !self.query.search.trim().is_empty() {
                self.filter_at = crate::keys::tick();
            }
            // A recording (a reopened export, an ended process) gets no new
            // rows: no Pause, no Follow.
            let live = self.style.streaming && !self.recorded;
            if live {
                let pause = if self.paused { "Resume" } else { "Pause" };
                if ui
                    .button(pause)
                    .on_hover_text("hold new rows back (they wait until Resume)")
                    .clicked()
                {
                    let p = !self.paused;
                    self.set_paused(p);
                }
            }
            if self.style.streaming {
                if ui
                    .add_enabled(!self.is_empty(), egui::Button::new("Clear"))
                    .on_hover_text(if self.removable {
                        "hide the rows there are now (Show cleared brings them back). To remove \
                         rows for good: dd the selected row, dD every row (their data is let go; \
                         an export has what is left)"
                    } else {
                        "hide the rows there are now (nothing is deleted)"
                    })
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
            }
            if live {
                let r = ui.checkbox(&mut self.follow, "Follow").on_hover_text(
                    if self.follow_held {
                        "off while a row is selected, so it stays in view: deselect it (or tick \
                         this) to follow the newest rows again"
                    } else {
                        "keep the newest rows in view (selecting a row stops it)"
                    },
                );
                if r.changed() {
                    self.follow_held = false;
                }
            }
            self.columns_menu(ui);
            let mut status = format!("{} of {} {}", self.view.len(), self.len(), self.style.noun);
            if self.paused {
                status.push_str(&format!(" · paused, {} waiting", self.pending.len()));
            }
            if self.cleared_count > 0 {
                status.push_str(&format!(" · {} cleared", self.cleared_count));
            }
            let dropped = self.dropped();
            if dropped > 0 {
                status.push_str(&format!(" · {dropped} older dropped"));
            }
            // Whole, never broken across lines: the wrapped toolbar moves it
            // to the next line instead.
            let r = ui.add(egui::Label::new(RichText::new(status).weak()).extend());
            if dropped > 0 {
                r.on_hover_text(format!(
                    "The oldest {} were let go to keep earwig's memory bounded \
                     (a row cap, a memory budget, and for a proxy a day untouched).",
                    self.style.noun
                ));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use earwig_core::{Level, LineFormat, LogRecord, LogSource};

    fn line(id: u64) -> LogRecord {
        LogRecord {
            id,
            pid: 1,
            ts_ms: id,
            level: Level::Info,
            source: LogSource::Stdout,
            target: None,
            message: format!("line {id}"),
            fields: Default::default(),
            format: LineFormat::Text,
            raw: format!("line {id}"),
            access: None,
        }
    }

    #[test]
    fn a_table_left_paused_holds_at_most_its_cap_waiting() {
        let mut t = crate::views::logs_table();
        let cap = t.data.cap();
        t.set_paused(true);
        // The same rows updated over and over: one waiting each.
        for round in 0..20 {
            for id in 0..100 {
                let mut l = line(id);
                l.message = format!("update {round}");
                t.push(l);
            }
        }
        assert_eq!(t.pending.len(), 100);
        // More new rows than the table keeps.
        for id in 100..(cap as u64 * 2) {
            t.push(line(id));
        }
        assert!(t.pending.len() <= cap, "{} waiting", t.pending.len());
        assert!(t.dropped() > 0, "the status line says rows were dropped");
        t.set_paused(false);
        assert!(t.len() <= cap && t.pending.is_empty());
        assert_eq!(t.data.rows().last().unwrap().id, cap as u64 * 2 - 1);
    }

    #[test]
    fn clear_forgets_the_ids_of_rows_since_dropped() {
        let mut t = crate::views::logs_table();
        let cap = t.data.cap() as u64;
        let mut next = 0;
        // Clear, then a table's worth of new rows, many times over.
        for _ in 0..5 {
            for _ in 0..cap {
                t.push(line(next));
                next += 1;
            }
            t.clear_view();
        }
        assert!(
            t.cleared.len() <= cap as usize,
            "{} ids kept for a table of {cap}",
            t.cleared.len()
        );
        t.visible();
        assert_eq!(
            t.cleared_len(),
            t.data.len(),
            "every row there is was cleared"
        );
        // The cleared rows all dropped since: drawing forgets their ids.
        for _ in 0..cap {
            t.push(line(next));
            next += 1;
        }
        t.visible();
        assert!(t.cleared.is_empty(), "{} ids kept", t.cleared.len());
    }
}
