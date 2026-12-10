//! Panes inside tabs: the list logic of plyterm's model, dwm layout with nmaster.
//!
//! A window has tabs and a tab has one or more panes. The shell keeps one web view per pane;
//! this module keeps everything else: the pane order, which pane is focused, the layout
//! (`tile` or `monocle`), the master share and the master count, and the operations that
//! move panes within a tab and between tabs. It is generic over the pane payload `P` so the
//! rules are unit-tested without a browser, the same way the key parser is; the shell's
//! `Pane` (browser, id, title, ...) is just the `P` it stores.
//!
//! Panes are stored in dwm order: the masters first, then the stack from top to bottom.
//! Every operation that dwm has (zoom, nmaster, mfact) is defined on that order, so the
//! geometry in [`Tab::rects`] and the focus rules in [`Tab::focus_dir`] both derive from it
//! and never disagree about which pane is where.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

/// Tab ids come from one counter for the whole process, so a tab's id is unique across
/// windows and never reused, whatever happens to the tab list.
static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

/// Pane ids, the same way: one counter for the process. A pane keeps its id while its web
/// view is discarded and recreated (`ermine_core::discard`), which is why it is not the
/// browser's own id.
static NEXT_PANE_ID: AtomicU64 = AtomicU64::new(1);

/// A new pane id, unique across windows and never reused.
pub fn next_pane_id() -> u64 {
    NEXT_PANE_ID.fetch_add(1, Ordering::Relaxed)
}

/// Parse a `TAB.PANE` reference (`2.3`: tab 2, its third pane; both 1-based), the form
/// the tab completion inserts for a pane. Plain numbers and anything else are `None`.
pub fn parse_tab_pane(s: &str) -> Option<(i64, usize)> {
    let (tab, pane) = s.split_once('.')?;
    let all_digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    let tab_digits = tab.strip_prefix('-').unwrap_or(tab);
    if !all_digits(tab_digits) || !all_digits(pane) {
        return None;
    }
    let pane: usize = pane.parse().ok()?;
    (pane >= 1).then_some((tab.parse().ok()?, pane))
}

/// The prefix that makes a tab argument a tab name (`tab-select name:work`,
/// `ermine-cli focus name:work`).
pub const NAME_PREFIX: &str = "name:";

/// Which tab a typed name picks (`tab-rename`'s names).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameMatch {
    /// The tab at this index.
    One(usize),
    /// Several tabs' names match it equally well: their indexes.
    Several(Vec<usize>),
    /// No tab's name matches.
    None,
}

/// The tab named `needle` among `names` (each tab's name, in tab order): the tab whose
/// name is exactly `needle`, else the one whose name is `needle` in any case, else the
/// one whose name starts with it (any case), else the one whose name contains it. At each
/// step a single tab wins; several stop the search (`Several`), since a later step would
/// only pick among more. An empty needle matches nothing.
pub fn match_name(names: &[Option<&str>], needle: &str) -> NameMatch {
    let needle = needle.trim();
    if needle.is_empty() {
        return NameMatch::None;
    }
    let lower = needle.to_lowercase();
    let named = || {
        names
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n.map(|n| (i, n, n.to_lowercase())))
    };
    // Each step tests (the name, the name in lower case).
    type Step<'s> = &'s dyn Fn(&str, &str) -> bool;
    let steps: [Step; 4] = [
        &|n, _| n == needle,
        &|_, l| l == lower,
        &|_, l| l.starts_with(&lower),
        &|_, l| l.contains(&lower),
    ];
    for step in steps {
        let hits: Vec<usize> = named()
            .filter(|(_, n, l)| step(n, l))
            .map(|(i, ..)| i)
            .collect();
        match hits.len() {
            0 => continue,
            1 => return NameMatch::One(hits[0]),
            _ => return NameMatch::Several(hits),
        }
    }
    NameMatch::None
}

/// Smallest and largest master share. dwm uses 0.05..0.95; 0.1..0.9 keeps a column wide
/// enough to read a page in, and matches 0.23's `tabs.tile.ratio` clamp.
pub const MIN_RATIO: f32 = 0.1;
pub const MAX_RATIO: f32 = 0.9;
/// The share used when a caller hands in something that is not a number.
pub const DEFAULT_RATIO: f32 = 0.55;

/// How a tab shows its panes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    /// dwm's tile: masters in the left column, the stack in the right one.
    #[default]
    Tile,
    /// Only the focused pane, filling the tab. The others stay alive but hidden, which is
    /// what "tiling off" means in this model: panes are never scattered into tabs.
    Monocle,
}

impl Layout {
    /// The `panes.layout` / `pane-layout` value.
    pub fn name(self) -> &'static str {
        match self {
            Layout::Tile => "tile",
            Layout::Monocle => "monocle",
        }
    }

    pub fn parse(name: &str) -> Option<Layout> {
        match name {
            "tile" => Some(Layout::Tile),
            "monocle" => Some(Layout::Monocle),
            _ => None,
        }
    }
}

/// Where [`Tab::add`] puts a new pane (`panes.new_position`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NewPosition {
    /// The bottom of the stack, plyterm's default: the panes already on screen keep their
    /// places and the new one is the last in dwm order.
    #[default]
    Stack,
    /// Index 0, so the new pane becomes the (first) master and pushes the others down.
    Master,
}

impl NewPosition {
    pub fn name(self) -> &'static str {
        match self {
            NewPosition::Stack => "stack",
            NewPosition::Master => "master",
        }
    }

    pub fn parse(name: &str) -> Option<NewPosition> {
        match name {
            "stack" => Some(NewPosition::Stack),
            "master" => Some(NewPosition::Master),
            _ => None,
        }
    }
}

/// A focus move for [`Tab::focus_dir`] (`pane-focus DIR`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
    /// The next pane in dwm order, wrapping.
    Next,
    /// The previous pane in dwm order, wrapping.
    Prev,
    /// The first master (index 0).
    Master,
}

impl Dir {
    pub const ALL: [Dir; 7] = [
        Dir::Left,
        Dir::Right,
        Dir::Up,
        Dir::Down,
        Dir::Next,
        Dir::Prev,
        Dir::Master,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Dir::Left => "left",
            Dir::Right => "right",
            Dir::Up => "up",
            Dir::Down => "down",
            Dir::Next => "next",
            Dir::Prev => "prev",
            Dir::Master => "master",
        }
    }

    pub fn parse(name: &str) -> Option<Dir> {
        Dir::ALL.into_iter().find(|d| d.name() == name)
    }
}

/// A rectangle in the shell's pixel space (logical pixels; the shell scales).
///
/// ermine-app has its own `Rect` next to its platform code; this one exists so the core
/// does not depend on it, and the shell converts at the boundary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// One past the last column.
    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    /// One past the last row.
    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }
}

/// What [`Tab::remove`] left behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removed {
    /// Other panes remain; the focus has moved to a neighbour if the removed pane had it.
    Some,
    /// That was the last pane. The tab is now empty and the caller must close it: an empty
    /// tab has no focused pane, and the accessors that return one panic on it.
    LastPane,
}

/// Why a cross-tab operation was refused. Indices in the messages are 1-based, as the
/// user types them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A tab index past the end of the list (0-based inside).
    NoSuchTab(usize),
    /// Moving or merging a tab into itself.
    SameTab,
    /// Breaking out the only pane of a tab, which would only replace the tab with a copy.
    OnlyPane,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoSuchTab(idx) => write!(f, "There's no tab with index {}!", idx + 1),
            Error::SameTab => f.write_str("The pane is already in that tab"),
            Error::OnlyPane => f.write_str("The tab has only one pane"),
        }
    }
}

impl std::error::Error for Error {}

/// One tab: its panes in dwm order and how they are laid out.
///
/// Invariant: while the tab has panes, `focused < panes.len()`. A tab becomes empty only
/// through [`Tab::remove`] returning [`Removed::LastPane`], after which the caller drops it.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab<P> {
    /// Stable for the tab's life, unique in the process, starting at 1 (RPC's tab id).
    id: u64,
    panes: Vec<P>,
    focused: usize,
    layout: Layout,
    ratio: f32,
    masters: usize,
    name: Option<String>,
    pinned: bool,
}

impl<P> Tab<P> {
    /// A tab with one pane. `ratio` is clamped to [`MIN_RATIO`]..=[`MAX_RATIO`] (a non-finite
    /// value becomes [`DEFAULT_RATIO`]) and `masters` to at least 1, so settings that slipped
    /// past validation cannot produce a degenerate layout.
    pub fn new(first: P, layout: Layout, ratio: f32, masters: usize) -> Self {
        Tab {
            id: NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            panes: vec![first],
            focused: 0,
            layout,
            ratio: clamp_ratio(ratio),
            masters: masters.max(1),
            name: None,
            pinned: false,
        }
    }

    /// The tab's id: assigned once by [`Tab::new`], kept through every pane operation (a
    /// tab that receives panes keeps its id; [`break_out`] makes a new tab, so a new id).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Panes in dwm order: masters, then the stack top to bottom.
    pub fn panes(&self) -> &[P] {
        &self.panes
    }

    pub fn panes_mut(&mut self) -> &mut [P] {
        &mut self.panes
    }

    /// The panes, for a caller that tears the tab down.
    pub fn into_panes(self) -> Vec<P> {
        self.panes
    }

    pub fn len(&self) -> usize {
        self.panes.len()
    }

    /// True only after [`Tab::remove`] took the last pane.
    pub fn is_empty(&self) -> bool {
        self.panes.is_empty()
    }

    pub fn get(&self, idx: usize) -> Option<&P> {
        self.panes.get(idx)
    }

    pub fn get_mut(&mut self, idx: usize) -> Option<&mut P> {
        self.panes.get_mut(idx)
    }

    /// Index of the focused pane.
    pub fn focused(&self) -> usize {
        self.focused
    }

    /// The focused pane: what every "current page" command acts on.
    ///
    /// # Panics
    /// On an empty tab (see [`Removed::LastPane`]).
    pub fn focused_pane(&self) -> &P {
        &self.panes[self.focused]
    }

    /// # Panics
    /// On an empty tab (see [`Removed::LastPane`]).
    pub fn focused_pane_mut(&mut self) -> &mut P {
        &mut self.panes[self.focused]
    }

    /// Focus pane `idx` (a click in it, a key pressed in it). Returns whether the focus
    /// changed; an index past the end is ignored.
    pub fn focus(&mut self, idx: usize) -> bool {
        if idx >= self.panes.len() || idx == self.focused {
            return false;
        }
        self.focused = idx;
        true
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
    }

    /// `pane-zoom`: monocle shows the focused pane alone, tile brings the others back.
    pub fn toggle_zoom(&mut self) {
        self.layout = match self.layout {
            Layout::Tile => Layout::Monocle,
            Layout::Monocle => Layout::Tile,
        };
    }

    /// Master column share of the width (dwm's mfact).
    pub fn ratio(&self) -> f32 {
        self.ratio
    }

    pub fn set_ratio(&mut self, ratio: f32) {
        self.ratio = clamp_ratio(ratio);
    }

    /// `pane-ratio +/-`: change the share by `delta`, clamped, rounded to hundredths so
    /// repeated 0.05 steps land on 0.60 and not 0.6000001 (the value shows in messages).
    pub fn ratio_step(&mut self, delta: f32) {
        let r = clamp_ratio(self.ratio + delta);
        self.ratio = ((r * 100.0).round() / 100.0).clamp(MIN_RATIO, MAX_RATIO);
    }

    /// The configured master count (dwm's nmaster). It may exceed the pane count after
    /// panes close; [`Tab::effective_masters`] is what the layout uses.
    pub fn masters(&self) -> usize {
        self.masters
    }

    pub fn set_masters(&mut self, masters: usize) {
        self.masters = masters.max(1);
    }

    /// `pane-masters +/-`. A step up stops while one pane is left for the stack: with every
    /// pane a master the tab is one column of stacked panes, which reads as "the split
    /// turned horizontal" and is how two side-by-side panes got lost to one stray key. (dwm
    /// lets nmaster grow past the client count; an explicit [`Tab::set_masters`] still can.)
    /// A step down goes to 1. Returns whether the count changed.
    pub fn masters_step(&mut self, delta: i32) -> bool {
        let n = self.panes.len() as i64;
        let before = self.masters;
        let top = if delta > 0 {
            // Never lower a count that an explicit set put above the limit.
            (n - 1)
                .max(1)
                .max(before.min(self.panes.len().max(1)) as i64)
        } else {
            n.max(1)
        };
        self.masters = (before as i64 + delta as i64).clamp(1, top) as usize;
        self.masters != before
    }

    /// `pane-reset`: the layout a new tab would get.
    pub fn reset(&mut self, layout: Layout, ratio: f32, masters: usize) {
        self.layout = layout;
        self.ratio = clamp_ratio(ratio);
        self.masters = masters.max(1);
    }

    /// How many panes are masters right now: `masters` capped by the pane count.
    pub fn effective_masters(&self) -> usize {
        self.masters.min(self.panes.len())
    }

    /// Whether pane `idx` is in the master column.
    pub fn is_master(&self, idx: usize) -> bool {
        idx < self.effective_masters()
    }

    /// Whether pane `idx` is shown: in monocle only the focused one, in tile all of them.
    pub fn is_visible(&self, idx: usize) -> bool {
        idx < self.panes.len() && (self.layout == Layout::Tile || idx == self.focused)
    }

    /// The user's name for the tab (`tab-rename`), shown instead of the page title.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn set_name(&mut self, name: Option<String>) {
        self.name = name;
    }

    pub fn pinned(&self) -> bool {
        self.pinned
    }

    pub fn set_pinned(&mut self, pinned: bool) {
        self.pinned = pinned;
    }

    /// Add a pane and focus it. `Stack` appends it (the bottom of the stack, or a master if
    /// the masters are not full yet); `Master` inserts it at index 0.
    pub fn add(&mut self, pane: P, at: NewPosition) {
        match at {
            NewPosition::Stack => {
                self.panes.push(pane);
                self.focused = self.panes.len() - 1;
            }
            NewPosition::Master => {
                self.panes.insert(0, pane);
                self.focused = 0;
            }
        }
    }

    /// Take pane `idx` out. If it had the focus, the focus goes to the pane that slid into
    /// its index (the one below it in dwm order), or to the previous one when it was the
    /// last; that is what closing a pane in dwm or plyterm does. Otherwise the focus stays
    /// on the same pane, whose index may shift down by one.
    ///
    /// The master count is left alone, as dwm leaves nmaster alone: when the panes come
    /// back, so does the column they had.
    ///
    /// # Panics
    /// If `idx` is out of range, like `Vec::remove`; the shell only removes panes it found.
    pub fn remove(&mut self, idx: usize) -> (P, Removed) {
        let pane = self.panes.remove(idx);
        let n = self.panes.len();
        if n == 0 {
            self.focused = 0;
            return (pane, Removed::LastPane);
        }
        if idx < self.focused || (idx == self.focused && idx == n) {
            self.focused -= 1;
        }
        (pane, Removed::Some)
    }

    /// `pane-promote`, dwm's zoom as 0.23 did it: a focused pane other than the first swaps
    /// with index 0 (it becomes the master); the first swaps with the second, so the key
    /// toggles between the two most important panes. The focus follows the pane that was
    /// focused, so the user keeps working where they were (dwm moves the focus to the new
    /// master instead; 0.23's `tile-zoom` did this, and its users are used to it).
    /// Returns whether anything moved.
    pub fn promote(&mut self) -> bool {
        if self.panes.len() < 2 {
            return false;
        }
        let other = if self.focused == 0 { 1 } else { 0 };
        self.panes.swap(self.focused, other);
        self.focused = other;
        true
    }

    /// The panes shown and where, as `(pane index, rect)` in index order.
    ///
    /// Monocle and a single pane: the focused pane gets the whole `area`. Tile: dwm with
    /// nmaster. The first `masters.min(n)` panes split the left column vertically, the rest
    /// split the right one; with no stack panes the masters take the full width. The master
    /// column is `round((width - gap) * ratio)` wide, 0.23's formula, so a two-pane tab
    /// looks exactly as it did.
    ///
    /// Columns and rows are separated by `gap` pixels (the chrome paints the borders there);
    /// otherwise the rects cover `area` exactly. Integer division leaves a remainder, which
    /// the last row of a column and the stack column absorb, so nothing is lost at the
    /// bottom or right edge.
    pub fn rects(&self, area: Rect, gap: i32) -> Vec<(usize, Rect)> {
        let n = self.panes.len();
        if n == 0 {
            return Vec::new();
        }
        if n == 1 || self.layout == Layout::Monocle {
            return vec![(self.focused, area)];
        }
        let gap = gap.max(0);
        let m = self.effective_masters();
        let s = n - m;
        let (master_w, stack_x) = if s == 0 {
            (area.width, area.right())
        } else {
            let w = (((area.width - gap) as f32) * self.ratio).round() as i32;
            let w = w.clamp(0, (area.width - gap).max(0));
            (w, area.x + w + gap)
        };
        let mut out = Vec::with_capacity(n);
        for (i, (y, h)) in split(area.y, area.height, m, gap).into_iter().enumerate() {
            out.push((i, Rect::new(area.x, y, master_w, h)));
        }
        if s > 0 {
            let stack_w = area.right() - stack_x;
            for (i, (y, h)) in split(area.y, area.height, s, gap).into_iter().enumerate() {
                out.push((m + i, Rect::new(stack_x, y, stack_w, h)));
            }
        }
        out
    }

    /// Move the focus in `dir`. Returns whether it moved.
    ///
    /// With one pane nothing moves. In monocle there is nothing to the left or below, so
    /// left/up act as prev and right/down as next: the same keys still cycle the zoomed
    /// pane. In tile, see [`Tab::dir_target`].
    pub fn focus_dir(&mut self, dir: Dir) -> bool {
        let target = self.dir_target(dir);
        self.focus(target)
    }

    /// Where [`Tab::focus_dir`] would go from the focused pane (the focused index itself
    /// when it would not move). Tile, with `m` masters and `s` stack panes:
    ///
    /// - **left** from the stack goes to the master that overlaps the pane's vertical band
    ///   the most, the top one on a tie; from a master (or with no stack) it stays.
    /// - **right** from a master goes to the stack pane that overlaps its band the most,
    ///   the top one on a tie (with one master every stack pane ties, so it is the first,
    ///   as in 0.23); from the stack it stays.
    /// - **down** walks dwm order: down a column, from the last master into the top of the
    ///   stack, and from the bottom of the stack back to its top (the stack wraps on itself,
    ///   0.23's rule). With no stack the master column wraps on itself.
    /// - **up** is the reverse walk: up a column, from the top of the stack to the last
    ///   master, and from the first master to the last pane (the bottom of the stack).
    /// - **next**/**prev** cycle every pane; **master** is index 0.
    ///
    /// With one master this is 0.23's `tile-focus` table exactly. Bands are the ideal
    /// fractions of the height (`i/s..(i+1)/s`), not the pixel rects, so the answer does not
    /// depend on the window size or the gap.
    pub fn dir_target(&self, dir: Dir) -> usize {
        let n = self.panes.len();
        let pos = self.focused;
        if n < 2 {
            return pos;
        }
        let next = (pos + 1) % n;
        let prev = (pos + n - 1) % n;
        match dir {
            Dir::Next => return next,
            Dir::Prev => return prev,
            Dir::Master => return 0,
            _ => {}
        }
        if self.layout == Layout::Monocle {
            return match dir {
                Dir::Left | Dir::Up => prev,
                _ => next,
            };
        }
        let m = self.effective_masters();
        let s = n - m;
        match dir {
            Dir::Left if pos >= m && s > 0 => best_overlap(pos - m, s, m),
            Dir::Right if pos < m && s > 0 => m + best_overlap(pos, m, s),
            Dir::Left | Dir::Right => pos,
            Dir::Down if pos + 1 < m => pos + 1,
            Dir::Down if pos + 1 == m => {
                if s > 0 {
                    m
                } else {
                    0
                }
            }
            Dir::Down => m + (pos - m + 1) % s,
            _ => {
                // Up.
                if pos == 0 { n - 1 } else { pos - 1 }
            }
        }
    }
}

fn clamp_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(MIN_RATIO, MAX_RATIO)
    } else {
        DEFAULT_RATIO
    }
}

/// Split `len` pixels starting at `start` into `k` runs separated by `gap`; the last run
/// takes the remainder so the runs end exactly at `start + len`.
fn split(start: i32, len: i32, k: usize, gap: i32) -> Vec<(i32, i32)> {
    let k32 = k as i32;
    let each = ((len - gap * (k32 - 1)) / k32).max(0);
    (0..k32)
        .map(|r| {
            let y = start + r * (each + gap);
            let h = if r == k32 - 1 { start + len - y } else { each };
            (y, h.max(0))
        })
        .collect()
}

/// Of `to_count` equal bands, the one that overlaps band `idx` of `from_count` equal bands
/// the most, the first on a tie. Bands are scaled to `from_count * to_count` so the
/// comparison is exact in integers.
fn best_overlap(idx: usize, from_count: usize, to_count: usize) -> usize {
    let (lo, hi) = (idx * to_count, (idx + 1) * to_count);
    let mut best = (0, 0);
    for j in 0..to_count {
        let (a, b) = (j * from_count, (j + 1) * from_count);
        let overlap = hi.min(b).saturating_sub(lo.max(a));
        if overlap > best.1 {
            best = (j, overlap);
        }
    }
    best.0
}

/// How tab indices changed after [`move_pane`] or [`merge`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveOutcome {
    /// Where the receiving tab is now.
    pub to_tab: usize,
    /// The source tab's old index if it was removed (it had no panes left).
    pub removed: Option<usize>,
}

impl MoveOutcome {
    /// The new index of a tab that was at `old` before the operation (the caller's current
    /// tab, a tab another window refers to, ...); `None` for the removed tab. Tabs after the
    /// removed one shift down by one; nothing else moves.
    pub fn map(&self, old: usize) -> Option<usize> {
        match self.removed {
            Some(r) if old == r => None,
            Some(r) if old > r => Some(old - 1),
            _ => Some(old),
        }
    }
}

fn check_tab<P>(tabs: &[Tab<P>], idx: usize) -> Result<(), Error> {
    if idx < tabs.len() {
        Ok(())
    } else {
        Err(Error::NoSuchTab(idx))
    }
}

/// `pane-break`: the focused pane of `tabs[tab_idx]` becomes a new single-pane tab at
/// `insert_at` (clamped to the end of the list). Returns the new tab's index.
///
/// The new tab copies the source tab's layout, ratio and master count, so a pane broken out
/// and moved back lands in the same kind of layout; the caller can apply `panes.layout`
/// afterwards if it prefers the setting. Name and pin are not copied: they belong to the
/// tab the user named or pinned.
///
/// Index shift: every tab at or after `insert_at` moves up by one, the source tab included
/// when `tab_idx >= insert_at`. Refused with [`Error::OnlyPane`] for a single-pane tab,
/// where breaking out would only replace the tab with a copy of itself.
pub fn break_out<P>(
    tabs: &mut Vec<Tab<P>>,
    tab_idx: usize,
    insert_at: usize,
) -> Result<usize, Error> {
    check_tab(tabs, tab_idx)?;
    let src = &mut tabs[tab_idx];
    if src.len() < 2 {
        return Err(Error::OnlyPane);
    }
    let focused = src.focused;
    let (pane, _) = src.remove(focused);
    let tab = Tab::new(pane, src.layout, src.ratio, src.masters);
    let at = insert_at.min(tabs.len());
    tabs.insert(at, tab);
    Ok(at)
}

/// `pane-move INDEX`: the focused pane of `from_tab` goes to the bottom of `to_tab`'s stack
/// and is focused there. A source tab left without panes is removed, as closing its last
/// pane would; [`MoveOutcome`] says where the target tab and any other index ended up.
pub fn move_pane<P>(
    tabs: &mut Vec<Tab<P>>,
    from_tab: usize,
    to_tab: usize,
) -> Result<MoveOutcome, Error> {
    check_tab(tabs, from_tab)?;
    check_tab(tabs, to_tab)?;
    if from_tab == to_tab {
        return Err(Error::SameTab);
    }
    let focused = tabs[from_tab].focused;
    let (pane, removed) = tabs[from_tab].remove(focused);
    tabs[to_tab].add(pane, NewPosition::Stack);
    if removed == Removed::Some {
        return Ok(MoveOutcome {
            to_tab,
            removed: None,
        });
    }
    tabs.remove(from_tab);
    Ok(MoveOutcome {
        to_tab: if to_tab > from_tab {
            to_tab - 1
        } else {
            to_tab
        },
        removed: Some(from_tab),
    })
}

/// `tab-merge INDEX`: every pane of `from_tab` joins the bottom of `into_tab`'s stack in
/// its dwm order, and `from_tab` is removed. The focus of `into_tab` stays where it was:
/// the user pulled the other tab's panes into the one they are working in.
pub fn merge<P>(
    tabs: &mut Vec<Tab<P>>,
    into_tab: usize,
    from_tab: usize,
) -> Result<MoveOutcome, Error> {
    check_tab(tabs, into_tab)?;
    check_tab(tabs, from_tab)?;
    if into_tab == from_tab {
        return Err(Error::SameTab);
    }
    let from = tabs.remove(from_tab);
    let to_tab = if into_tab > from_tab {
        into_tab - 1
    } else {
        into_tab
    };
    tabs[to_tab].panes.extend(from.panes);
    Ok(MoveOutcome {
        to_tab,
        removed: Some(from_tab),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_names_match_exact_then_case_then_prefix_then_substring() {
        let names = [
            Some("work"),
            None,
            Some("Mail"),
            Some("Worklog"),
            Some("news"),
            Some("work"),
        ];
        // Exact, but two tabs share it.
        assert_eq!(match_name(&names, "work"), NameMatch::Several(vec![0, 5]));
        assert_eq!(match_name(&names[..5], "work"), NameMatch::One(0));
        // Any case.
        assert_eq!(match_name(&names, "mail"), NameMatch::One(2));
        assert_eq!(match_name(&names, "WORKLOG"), NameMatch::One(3));
        // A prefix that one name has; "w" starts three.
        assert_eq!(match_name(&names, "workl"), NameMatch::One(3));
        assert_eq!(match_name(&names, "ne"), NameMatch::One(4));
        assert_eq!(match_name(&names, "w"), NameMatch::Several(vec![0, 3, 5]));
        // A substring.
        assert_eq!(match_name(&names, "ail"), NameMatch::One(2));
        assert_eq!(match_name(&names, "or"), NameMatch::Several(vec![0, 3, 5]));
        // Nothing, and nothing for an empty needle or for unnamed tabs.
        assert_eq!(match_name(&names, "zzz"), NameMatch::None);
        assert_eq!(match_name(&names, "  "), NameMatch::None);
        assert_eq!(match_name(&[None, None], "x"), NameMatch::None);
    }

    /// A tab with panes `0..n` (as payloads) in dwm order.
    fn tab(n: u32, masters: usize, ratio: f32) -> Tab<u32> {
        let mut t = Tab::new(0, Layout::Tile, ratio, masters);
        for p in 1..n {
            t.add(p, NewPosition::Stack);
        }
        t.focus(0);
        t
    }

    /// The rects must tile `area` with exactly `gap` between neighbours: columns from left
    /// to right touch the edges and are `gap` apart, rows inside a column likewise.
    fn assert_tiles(rects: &[(usize, Rect)], area: Rect, gap: i32) {
        let mut cols: Vec<(i32, i32, Vec<Rect>)> = Vec::new();
        for &(_, r) in rects {
            assert!(r.width > 0 && r.height > 0, "empty rect {r:?}");
            match cols.iter_mut().find(|c| c.0 == r.x) {
                Some(c) => {
                    assert_eq!(c.1, r.width, "ragged column");
                    c.2.push(r);
                }
                None => cols.push((r.x, r.width, vec![r])),
            }
        }
        cols.sort_by_key(|c| c.0);
        let mut x = area.x;
        for (i, (cx, cw, rows)) in cols.iter_mut().enumerate() {
            assert_eq!(*cx, x, "column {i} start");
            x = *cx + *cw + gap;
            rows.sort_by_key(|r| r.y);
            let mut y = area.y;
            for r in rows.iter() {
                assert_eq!(r.y, y, "row start in column {i}");
                y = r.bottom() + gap;
            }
            assert_eq!(
                rows.last().unwrap().bottom(),
                area.bottom(),
                "column {i} bottom"
            );
        }
        assert_eq!(x - gap, area.right(), "right edge");
    }

    /// Brute force: every pixel is covered at most once, and the uncovered ones are the
    /// gap strips (their count is the area minus the rects).
    fn assert_pixels(rects: &[(usize, Rect)], area: Rect, gap_pixels: i64) {
        let w = area.width as usize;
        let mut grid = vec![0u8; w * area.height as usize];
        for &(_, r) in rects {
            assert!(r.x >= area.x && r.y >= area.y);
            assert!(r.right() <= area.right() && r.bottom() <= area.bottom());
            for y in r.y..r.bottom() {
                for x in r.x..r.right() {
                    let cell = &mut grid[(y - area.y) as usize * w + (x - area.x) as usize];
                    *cell += 1;
                    assert_eq!(*cell, 1, "overlap at ({x},{y})");
                }
            }
        }
        let uncovered = grid.iter().filter(|&&c| c == 0).count() as i64;
        assert_eq!(uncovered, gap_pixels);
    }

    #[test]
    fn rects_tile_the_area_for_1_to_5_panes() {
        let area = Rect::new(13, 31, 997, 613);
        for gap in [0, 3] {
            for masters in [1, 2] {
                for ratio in [0.3, 0.55, 0.8] {
                    for n in 1..=5u32 {
                        let t = tab(n, masters, ratio);
                        let rects = t.rects(area, gap);
                        assert_eq!(rects.len(), n as usize, "n={n} m={masters} r={ratio}");
                        let idx: Vec<usize> = rects.iter().map(|r| r.0).collect();
                        assert_eq!(idx, (0..n as usize).collect::<Vec<_>>());
                        assert_tiles(&rects, area, gap);
                        // Gap pixels: one vertical strip when there is a stack, plus the
                        // horizontal strips inside each column.
                        let m = masters.min(n as usize) as i64;
                        let s = n as i64 - m;
                        let g = gap as i64;
                        let h = area.height as i64;
                        let mw = rects[0].1.width as i64;
                        let mut expected = (m - 1) * g * mw;
                        if s > 0 {
                            let sw = rects[m as usize].1.width as i64;
                            expected += g * h + (s - 1) * g * sw;
                        }
                        assert_pixels(&rects, area, expected);
                    }
                }
            }
        }
    }

    #[test]
    fn rects_master_width_follows_the_ratio() {
        let area = Rect::new(0, 30, 1000, 600);
        for (ratio, w) in [(0.3, 299), (0.55, 548), (0.8, 798)] {
            let r = tab(3, 1, ratio).rects(area, 3);
            assert_eq!(r[0].1.width, w);
            assert_eq!(r[1].1.x, w + 3);
            assert_eq!(r[1].1.width, 1000 - w - 3);
        }
    }

    #[test]
    fn rects_match_0_23() {
        // The numbers from 0.23's tiles.rs test: 1000x600 at y=30, ratio 0.55, 3 panes.
        let area = Rect::new(0, 30, 1000, 600);
        let r = tab(3, 1, 0.55).rects(area, 3);
        assert_eq!(r[0], (0, Rect::new(0, 30, 548, 600)));
        assert_eq!(r[1], (1, Rect::new(551, 30, 449, 298)));
        // The last row absorbs the remainder: 600 - 3 = 597 = 298 + 299.
        assert_eq!(r[2], (2, Rect::new(551, 331, 449, 299)));
    }

    #[test]
    fn rects_masters_take_full_width_without_a_stack() {
        let area = Rect::new(0, 0, 800, 600);
        let r = tab(2, 2, 0.55).rects(area, 3);
        assert_eq!(r[0], (0, Rect::new(0, 0, 800, 298)));
        assert_eq!(r[1], (1, Rect::new(0, 301, 800, 299)));
        // masters beyond the pane count behave like masters = n.
        assert_eq!(tab(2, 5, 0.55).rects(area, 3), r);
    }

    #[test]
    fn rects_single_pane_and_monocle_show_only_the_focused_pane() {
        let area = Rect::new(5, 6, 700, 500);
        assert_eq!(tab(1, 1, 0.55).rects(area, 3), vec![(0, area)]);
        let mut t = tab(4, 1, 0.55);
        t.focus(2);
        t.set_layout(Layout::Monocle);
        assert_eq!(t.rects(area, 3), vec![(2, area)]);
        assert!(t.is_visible(2) && !t.is_visible(0) && !t.is_visible(9));
        t.toggle_zoom();
        assert_eq!(t.layout(), Layout::Tile);
        assert_eq!(t.rects(area, 3).len(), 4);
        assert!(t.is_visible(0));
    }

    #[test]
    fn rects_survive_a_tiny_area() {
        let area = Rect::new(0, 0, 4, 5);
        for n in 1..=5 {
            for (_, r) in tab(n, 2, 0.55).rects(area, 3) {
                assert!(r.width >= 0 && r.height >= 0);
            }
        }
    }

    /// 0.23's `tile-focus` table, copied from `shell/tiles.rs`: position 0 is the master,
    /// 1.. the stack.
    fn focus_0_23(dir: &str, pos: usize, n: usize) -> usize {
        match dir {
            "master" | "left" => 0,
            "right" => {
                if pos == 0 && n > 1 {
                    1
                } else {
                    pos
                }
            }
            "down" => {
                if pos == 0 {
                    1.min(n - 1)
                } else {
                    (pos % (n - 1)) + 1
                }
            }
            "up" => {
                if pos == 0 {
                    n - 1
                } else if pos == 1 {
                    0
                } else {
                    pos - 1
                }
            }
            "prev" => (pos + n - 1) % n,
            _ => (pos + 1) % n,
        }
    }

    #[test]
    fn focus_reproduces_the_0_23_table_with_one_master() {
        for n in 1..=7u32 {
            for pos in 0..n as usize {
                for dir in Dir::ALL {
                    let mut t = tab(n, 1, 0.55);
                    t.focus(pos);
                    let want = focus_0_23(dir.name(), pos, n as usize);
                    assert_eq!(t.dir_target(dir), want, "{} from {pos} of {n}", dir.name());
                    assert_eq!(t.focus_dir(dir), want != pos);
                    assert_eq!(t.focused(), want);
                }
            }
        }
    }

    #[test]
    fn focus_table_one_master_spelled_out() {
        // Master + stack 1..3 (indices 1..3).
        let go = |from: usize, dir: Dir| {
            let mut t = tab(4, 1, 0.55);
            t.focus(from);
            t.focus_dir(dir);
            t.focused()
        };
        assert_eq!(go(0, Dir::Right), 1);
        assert_eq!(go(1, Dir::Down), 2);
        assert_eq!(go(2, Dir::Down), 3);
        assert_eq!(go(3, Dir::Down), 1); // the stack wraps on itself
        assert_eq!(go(1, Dir::Up), 0);
        assert_eq!(go(3, Dir::Left), 0);
        assert_eq!(go(0, Dir::Down), 1);
        assert_eq!(go(0, Dir::Up), 3);
        assert_eq!(go(0, Dir::Left), 0);
        assert_eq!(go(2, Dir::Right), 2);
        assert_eq!(go(3, Dir::Next), 0);
        assert_eq!(go(0, Dir::Prev), 3);
        assert_eq!(go(2, Dir::Master), 0);
    }

    #[test]
    fn focus_with_two_masters() {
        // M0 M1 | S0 S1 S2  (indices 0 1 | 2 3 4). Bands: M0 [0,1/2), M1 [1/2,1);
        // S0 [0,1/3), S1 [1/3,2/3), S2 [2/3,1).
        let go = |from: usize, dir: Dir| {
            let mut t = tab(5, 2, 0.55);
            t.focus(from);
            t.focus_dir(dir);
            t.focused()
        };
        assert_eq!(go(0, Dir::Down), 1);
        assert_eq!(go(1, Dir::Down), 2); // last master -> top of the stack
        assert_eq!(go(2, Dir::Down), 3);
        assert_eq!(go(4, Dir::Down), 2); // stack wraps
        assert_eq!(go(2, Dir::Up), 1); // top of the stack -> last master
        assert_eq!(go(1, Dir::Up), 0);
        assert_eq!(go(0, Dir::Up), 4); // first master -> bottom of the stack
        assert_eq!(go(0, Dir::Right), 2); // M0 overlaps S0 most
        assert_eq!(go(1, Dir::Right), 4); // M1 overlaps S2 most
        assert_eq!(go(2, Dir::Left), 0);
        assert_eq!(go(3, Dir::Left), 0); // S1 overlaps both equally: the top one
        assert_eq!(go(4, Dir::Left), 1);
        assert_eq!(go(1, Dir::Left), 1); // already in the left column
        assert_eq!(go(3, Dir::Right), 3);
        assert_eq!(go(1, Dir::Master), 0);

        // M0 M1 M2 | S0 S1: S1 [1/2,1) overlaps M2 [2/3,1) more than M1.
        let mut t = tab(5, 3, 0.55);
        t.focus(4);
        assert_eq!(t.dir_target(Dir::Left), 2);
        t.focus(1);
        assert_eq!(t.dir_target(Dir::Right), 3); // M1 [1/3,2/3) vs S0 [0,1/2), S1: tie
    }

    #[test]
    fn focus_with_only_masters_wraps_the_column() {
        let mut t = tab(3, 3, 0.55);
        t.focus(2);
        assert!(t.focus_dir(Dir::Down));
        assert_eq!(t.focused(), 0);
        assert!(t.focus_dir(Dir::Up));
        assert_eq!(t.focused(), 2);
        assert!(!t.focus_dir(Dir::Left));
        assert!(!t.focus_dir(Dir::Right));
    }

    #[test]
    fn focus_single_pane_is_a_no_op() {
        let mut t = tab(1, 1, 0.55);
        for dir in Dir::ALL {
            assert!(!t.focus_dir(dir));
            assert_eq!(t.focused(), 0);
        }
        t.set_layout(Layout::Monocle);
        for dir in Dir::ALL {
            assert!(!t.focus_dir(dir));
        }
    }

    #[test]
    fn focus_in_monocle_cycles() {
        let mut t = tab(3, 1, 0.55);
        t.set_layout(Layout::Monocle);
        assert!(t.focus_dir(Dir::Right));
        assert_eq!(t.focused(), 1);
        assert!(t.focus_dir(Dir::Down));
        assert_eq!(t.focused(), 2);
        assert!(t.focus_dir(Dir::Right));
        assert_eq!(t.focused(), 0);
        assert!(t.focus_dir(Dir::Left));
        assert_eq!(t.focused(), 2);
        assert!(t.focus_dir(Dir::Up));
        assert_eq!(t.focused(), 1);
        assert!(t.focus_dir(Dir::Master));
        assert_eq!(t.focused(), 0);
    }

    #[test]
    fn dir_names_round_trip() {
        for d in Dir::ALL {
            assert_eq!(Dir::parse(d.name()), Some(d));
        }
        assert_eq!(Dir::parse("sideways"), None);
        assert_eq!(Layout::parse("monocle"), Some(Layout::Monocle));
        assert_eq!(Layout::parse("toggle"), None);
        assert_eq!(
            NewPosition::parse(NewPosition::Master.name()),
            Some(NewPosition::Master)
        );
    }

    #[test]
    fn add_stack_and_master() {
        let mut t = Tab::new("a", Layout::Tile, 0.55, 1);
        t.add("b", NewPosition::Stack);
        assert_eq!(t.panes(), ["a", "b"]);
        assert_eq!(t.focused(), 1);
        t.add("c", NewPosition::Stack);
        assert_eq!(t.panes(), ["a", "b", "c"]);
        assert_eq!(*t.focused_pane(), "c");
        t.add("m", NewPosition::Master);
        assert_eq!(t.panes(), ["m", "a", "b", "c"]);
        assert_eq!(t.focused(), 0);
        assert!(t.is_master(0) && !t.is_master(1));
    }

    #[test]
    fn remove_moves_focus_to_the_neighbour() {
        let mut t = Tab::new("a", Layout::Tile, 0.55, 1);
        for p in ["b", "c", "d"] {
            t.add(p, NewPosition::Stack);
        }
        // Focused in the middle: the pane that slides into the index takes the focus.
        t.focus(1);
        assert_eq!(t.remove(1), ("b", Removed::Some));
        assert_eq!(t.panes(), ["a", "c", "d"]);
        assert_eq!(*t.focused_pane(), "c");
        // Focused last: the previous one.
        t.focus(2);
        assert_eq!(t.remove(2), ("d", Removed::Some));
        assert_eq!(*t.focused_pane(), "c");
        // A pane before the focused one: the focus stays on the same pane.
        assert_eq!(t.remove(0), ("a", Removed::Some));
        assert_eq!(t.focused(), 0);
        assert_eq!(*t.focused_pane(), "c");
        // A pane after the focused one.
        t.add("e", NewPosition::Stack);
        t.focus(0);
        assert_eq!(t.remove(1), ("e", Removed::Some));
        assert_eq!(*t.focused_pane(), "c");
        // The last pane: the tab must close.
        assert_eq!(t.remove(0), ("c", Removed::LastPane));
        assert!(t.is_empty());
        assert!(t.rects(Rect::new(0, 0, 10, 10), 3).is_empty());
    }

    #[test]
    fn promote_from_stack_and_from_master() {
        let mut t = Tab::new("a", Layout::Tile, 0.55, 1);
        t.add("b", NewPosition::Stack);
        t.add("c", NewPosition::Stack);
        // From the stack: swap with the master, the focus follows.
        assert!(t.promote());
        assert_eq!(t.panes(), ["c", "b", "a"]);
        assert_eq!(t.focused(), 0);
        // From the master: swap with the first stack pane, the focus follows.
        assert!(t.promote());
        assert_eq!(t.panes(), ["b", "c", "a"]);
        assert_eq!(t.focused(), 1);
        assert_eq!(*t.focused_pane(), "c");
        let mut one = Tab::new("x", Layout::Tile, 0.55, 1);
        assert!(!one.promote());
    }

    #[test]
    fn ratio_and_masters_steps_clamp() {
        let mut t = tab(3, 1, 0.55);
        t.ratio_step(0.05);
        assert_eq!(t.ratio(), 0.6);
        for _ in 0..20 {
            t.ratio_step(0.05);
        }
        assert_eq!(t.ratio(), MAX_RATIO);
        for _ in 0..30 {
            t.ratio_step(-0.05);
        }
        assert_eq!(t.ratio(), MIN_RATIO);
        assert_eq!(
            Tab::new(0, Layout::Tile, f32::NAN, 0).ratio(),
            DEFAULT_RATIO
        );
        assert_eq!(Tab::new(0, Layout::Tile, 2.0, 0).masters(), 1);

        // Three panes: a second master, but never a third (one pane stays in the stack).
        assert!(t.masters_step(1));
        assert_eq!(t.masters(), 2);
        assert!(!t.masters_step(5));
        assert_eq!(t.masters(), 2);
        assert!(t.masters_step(-10));
        assert_eq!(t.masters(), 1);
        let mut one = tab(1, 1, 0.55);
        assert!(!one.masters_step(1));
        assert_eq!(one.masters(), 1);
        // Two panes side by side stay side by side.
        let mut two = tab(2, 1, 0.55);
        assert!(!two.masters_step(1));
        assert_eq!(two.masters(), 1);
        // An explicit count above the limit is kept by a step up and leaves by a step down.
        two.set_masters(2);
        assert!(!two.masters_step(1));
        assert_eq!(two.masters(), 2);
        assert!(two.masters_step(-1));
        assert_eq!(two.masters(), 1);
        t.set_masters(3);
        t.set_layout(Layout::Monocle);
        t.reset(Layout::Tile, 0.55, 1);
        assert_eq!(
            (t.layout(), t.ratio(), t.masters()),
            (Layout::Tile, 0.55, 1)
        );
    }

    #[test]
    fn name_and_pin() {
        let mut t = tab(1, 1, 0.55);
        assert_eq!(t.name(), None);
        t.set_name(Some("work".into()));
        t.set_pinned(true);
        assert_eq!(t.name(), Some("work"));
        assert!(t.pinned());
    }

    /// Tabs whose panes are `&str` labels; the first pane of each is focused.
    fn tabs(spec: &[&[&'static str]]) -> Vec<Tab<&'static str>> {
        spec.iter()
            .map(|panes| {
                let mut t = Tab::new(panes[0], Layout::Tile, 0.55, 1);
                for p in &panes[1..] {
                    t.add(*p, NewPosition::Stack);
                }
                t.focus(0);
                t
            })
            .collect()
    }

    fn shape(tabs: &[Tab<&'static str>]) -> Vec<Vec<&'static str>> {
        tabs.iter().map(|t| t.panes().to_vec()).collect()
    }

    #[test]
    fn break_out_makes_a_new_tab() {
        let mut ts = tabs(&[&["a"], &["b", "c", "d"], &["e"]]);
        ts[1].focus(1);
        ts[1].set_ratio(0.7);
        ts[1].set_name(Some("named".into()));
        let new = break_out(&mut ts, 1, 2).unwrap();
        assert_eq!(new, 2);
        assert_eq!(
            shape(&ts),
            [vec!["a"], vec!["b", "d"], vec!["c"], vec!["e"]]
        );
        assert_eq!(*ts[1].focused_pane(), "d");
        assert_eq!(ts[2].ratio(), 0.7);
        assert_eq!(ts[2].name(), None);

        // Inserting before the source shifts the source up by one.
        let new = break_out(&mut ts, 1, 0).unwrap();
        assert_eq!(new, 0);
        assert_eq!(
            shape(&ts),
            [vec!["d"], vec!["a"], vec!["b"], vec!["c"], vec!["e"]]
        );
        // Past the end is clamped.
        ts[4].add("f", NewPosition::Stack);
        assert_eq!(break_out(&mut ts, 4, 99), Ok(5));
        assert_eq!(*ts[5].focused_pane(), "f");

        assert_eq!(break_out(&mut ts, 0, 1), Err(Error::OnlyPane));
        assert_eq!(break_out(&mut ts, 9, 1), Err(Error::NoSuchTab(9)));
        assert_eq!(ts.len(), 6);
    }

    #[test]
    fn move_pane_to_the_bottom_of_the_target_stack() {
        let mut ts = tabs(&[&["a", "b"], &["c", "d"]]);
        ts[0].focus(1);
        let out = move_pane(&mut ts, 0, 1).unwrap();
        assert_eq!(
            out,
            MoveOutcome {
                to_tab: 1,
                removed: None
            }
        );
        assert_eq!(shape(&ts), [vec!["a"], vec!["c", "d", "b"]]);
        assert_eq!(*ts[1].focused_pane(), "b");
        assert_eq!(*ts[0].focused_pane(), "a");
        assert_eq!(out.map(0), Some(0));
    }

    #[test]
    fn move_pane_closes_an_empty_source_and_shifts_indices() {
        // Source before the target: the target and everything after the source shift down.
        let mut ts = tabs(&[&["x"], &["a"], &["y"], &["c"]]);
        let out = move_pane(&mut ts, 1, 3).unwrap();
        assert_eq!(
            out,
            MoveOutcome {
                to_tab: 2,
                removed: Some(1)
            }
        );
        assert_eq!(shape(&ts), [vec!["x"], vec!["y"], vec!["c", "a"]]);
        assert_eq!(out.map(0), Some(0));
        assert_eq!(out.map(1), None);
        assert_eq!(out.map(2), Some(1));
        assert_eq!(out.map(3), Some(2));

        // Source after the target: the target keeps its index.
        let mut ts = tabs(&[&["c"], &["y"], &["a"]]);
        let out = move_pane(&mut ts, 2, 0).unwrap();
        assert_eq!(out.to_tab, 0);
        assert_eq!(out.removed, Some(2));
        assert_eq!(shape(&ts), [vec!["c", "a"], vec!["y"]]);
        assert_eq!(out.map(1), Some(1));

        assert_eq!(move_pane(&mut ts, 0, 0), Err(Error::SameTab));
        assert_eq!(move_pane(&mut ts, 0, 5), Err(Error::NoSuchTab(5)));
        assert_eq!(move_pane(&mut ts, 7, 0), Err(Error::NoSuchTab(7)));
    }

    #[test]
    fn break_then_move_back_round_trips() {
        let mut ts = tabs(&[&["a", "b", "c"]]);
        ts[0].focus(2);
        let new = break_out(&mut ts, 0, 1).unwrap();
        assert_eq!(shape(&ts), [vec!["a", "b"], vec!["c"]]);
        let out = move_pane(&mut ts, new, 0).unwrap();
        assert_eq!(out.to_tab, 0);
        assert_eq!(shape(&ts), [vec!["a", "b", "c"]]);
        assert_eq!(*ts[0].focused_pane(), "c");
    }

    #[test]
    fn merge_brings_every_pane_and_removes_the_source() {
        let mut ts = tabs(&[&["a", "b"], &["x"], &["c", "d", "e"]]);
        ts[0].focus(1);
        let out = merge(&mut ts, 0, 2).unwrap();
        assert_eq!(
            out,
            MoveOutcome {
                to_tab: 0,
                removed: Some(2)
            }
        );
        assert_eq!(shape(&ts), [vec!["a", "b", "c", "d", "e"], vec!["x"]]);
        assert_eq!(*ts[0].focused_pane(), "b"); // the focus stays put

        // Merging from an earlier tab shifts the target down.
        let mut ts = tabs(&[&["c"], &["x"], &["a"]]);
        let out = merge(&mut ts, 2, 0).unwrap();
        assert_eq!(out.to_tab, 1);
        assert_eq!(shape(&ts), [vec!["x"], vec!["a", "c"]]);
        assert_eq!(out.map(1), Some(0));
        assert_eq!(out.map(0), None);

        assert_eq!(merge(&mut ts, 1, 1), Err(Error::SameTab));
        assert_eq!(merge(&mut ts, 3, 0), Err(Error::NoSuchTab(3)));
        assert_eq!(
            Error::NoSuchTab(3).to_string(),
            "There's no tab with index 4!"
        );
    }

    #[test]
    fn tab_ids_are_unique_and_survive_pane_moves() {
        let mut ts = tabs(&[&["a", "b"], &["x"]]);
        let (a, x) = (ts[0].id(), ts[1].id());
        assert!(a >= 1 && x > a);
        // The tab that receives a pane keeps its id; the source keeps its own.
        let out = move_pane(&mut ts, 0, 1).unwrap();
        assert_eq!((ts[0].id(), ts[out.to_tab].id()), (a, x));
        // Breaking out makes a new tab with a new id.
        let new = break_out(&mut ts, 1, 2).unwrap();
        let b = ts[new].id();
        assert!(b > x);
        // Merging removes the source; the target keeps its id.
        let out = merge(&mut ts, 0, new).unwrap();
        assert_eq!(ts[out.to_tab].id(), a);
        assert!(ts.iter().all(|t| t.id() != b));
    }

    #[test]
    fn tab_pane_references() {
        assert_eq!(parse_tab_pane("2.3"), Some((2, 3)));
        assert_eq!(parse_tab_pane("-1.1"), Some((-1, 1)));
        assert_eq!(parse_tab_pane("12.10"), Some((12, 10)));
        for s in [
            "2", "2.", ".3", "2.0", "a.b", "2.3.4", "10.0.0.1", "2.x", "", "+1.2",
        ] {
            assert_eq!(parse_tab_pane(s), None, "{s}");
        }
    }
}
