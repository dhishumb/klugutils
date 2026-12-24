use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use anyhow::{Context, Result};
use glyphon::{
    Attrs, Buffer, Cache, Color, Family, FontSystem, Metrics, Resolution, Shaping, Style,
    SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight, fontdb,
};
use ply_config::TabBar;
use rayon::prelude::*;

/// The font database every `FontSystem` in the process is cloned from:
/// the main thread's and each rayon worker's. System fonts are scanned
/// once, and every system sees the same face IDs by construction.
///
/// cosmic-text 0.12's `FontSystem` fully loads every *monospaced* face
/// the moment it's built (rustybuzz tables and all), to serve its
/// `Family::Monospace` fallback. With a large collection installed (324
/// Iosevka faces is ~220 MB) and one system per core, that was ~2.4 GB
/// of heap allocated at startup and never read again. Those tables are
/// only consulted when the family is `Monospace`, so for a named family
/// `db` carries the same faces, in the same order, with `monospaced`
/// cleared: nothing is loaded up front and shaping picks the same fonts.
struct FontDb {
    /// Bumped on every rebuild; a worker holding an older system rebuilds.
    generation: u64,
    named_family: bool,
    locale: String,
    /// The scan, flags untouched.
    base: fontdb::Database,
    db: fontdb::Database,
}

impl FontDb {
    fn font_system(&self) -> FontSystem {
        FontSystem::new_with_locale_and_db(self.locale.clone(), self.db.clone())
    }
}

static FONT_DB: RwLock<Option<Arc<FontDb>>> = RwLock::new(None);
static FONT_DB_GENERATION: AtomicU64 = AtomicU64::new(0);

/// An empty database with the generic families cosmic-text's
/// `FontSystem::new` sets, so `Family::Monospace` etc. resolve alike.
fn new_font_db() -> fontdb::Database {
    let mut db = fontdb::Database::new();
    db.set_monospace_family("Fira Mono");
    db.set_sans_serif_family("Fira Sans");
    db.set_serif_family("DejaVu Serif");
    db
}

/// `base`'s faces re-pushed in order into a fresh database, so both
/// variants assign identical IDs (glyph caches key on them). A named
/// family drops the `monospaced` flag; see `FontDb`.
fn font_db_variant(base: &fontdb::Database, named_family: bool) -> fontdb::Database {
    let mut db = new_font_db();
    for face in base.faces() {
        let mut face = face.clone();
        face.monospaced &= !named_family;
        db.push_face_info(face);
    }
    db
}

/// The shared database for a configured family (`""` = `Monospace`),
/// scanning system fonts on first use and re-deriving the variant when
/// the family switches between named and generic.
fn font_db(family: &str) -> Arc<FontDb> {
    let named_family = !family.is_empty();
    let mut slot = FONT_DB.write().unwrap_or_else(|e| e.into_inner());
    if let Some(cur) = slot.as_ref()
        && cur.named_family == named_family
    {
        return cur.clone();
    }
    let (locale, base) = match slot.as_ref() {
        Some(cur) => (cur.locale.clone(), cur.base.clone()),
        None => {
            let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".into());
            let mut base = new_font_db();
            base.load_system_fonts();
            (locale, base)
        }
    };
    let generation = FONT_DB_GENERATION.fetch_add(1, AtomicOrdering::SeqCst) + 1;
    let fonts = Arc::new(FontDb {
        generation,
        named_family,
        locale,
        db: font_db_variant(&base, named_family),
        base,
    });
    *slot = Some(fonts.clone());
    fonts
}

/// Whether an upright face of `family` is installed. cosmic-text picks
/// a family's faces by exact style (`Attrs::matches`), so a family whose
/// regular face is missing never matches the `Style::Normal` rows ask for.
fn has_upright_face(db: &fontdb::Database, family: &str) -> bool {
    db.faces().any(|f| {
        f.style == fontdb::Style::Normal && f.families.iter().any(|(name, _)| name == family)
    })
}

/// The style italic cells are shaped in for `family`: its italic face,
/// its oblique face, or its upright face when it has neither. Style is
/// the one attribute cosmic-text matches exactly (weight is nearest),
/// so asking a family with no italic face for `Style::Italic` matches
/// nothing and the run lands in whatever proportional system font
/// claims the glyphs: Copilot's italic "thinking" line and kludge's
/// search prompt came out in a sans with FiraCode Nerd Font Mono. The
/// platform monospace (`""`) is left to cosmic-text, which resolves it
/// to a family that ships every style.
fn italic_style(family: &str) -> Style {
    if family.is_empty() {
        return Style::Italic;
    }
    let fonts = font_db_scan();
    let has = |style: fontdb::Style| {
        fonts
            .base
            .faces()
            .any(|f| f.style == style && f.families.iter().any(|(name, _)| name == family))
    };
    if has(fontdb::Style::Italic) {
        Style::Italic
    } else if has(fontdb::Style::Oblique) {
        Style::Oblique
    } else {
        tracing::info!(
            family,
            "no italic face installed; italic text uses the upright face"
        );
        Style::Normal
    }
}

/// Whether a face can draw text: it has an outline for `M`. Icon fonts
/// have no `M`, and bitmap-only fonts (`GB18030 Bitmap` ships with
/// macOS, flagged monospaced) have no outlines at all; both are
/// unreadable as a terminal font, and the picker stepped through them.
fn is_text_face(db: &fontdb::Database, id: fontdb::ID) -> bool {
    struct Seen(bool);
    impl ttf_parser::OutlineBuilder for Seen {
        fn move_to(&mut self, _: f32, _: f32) {
            self.0 = true;
        }
        fn line_to(&mut self, _: f32, _: f32) {
            self.0 = true;
        }
        fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {
            self.0 = true;
        }
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
            self.0 = true;
        }
        fn close(&mut self) {}
    }
    db.with_face_data(id, |data, index| {
        let Ok(face) = ttf_parser::Face::parse(data, index) else {
            return false;
        };
        let Some(gid) = face.glyph_index('M') else {
            return false;
        };
        let mut seen = Seen(false);
        face.outline_glyph(gid, &mut seen).is_some() && seen.0
    })
    .unwrap_or(false)
}

/// Whether `family` can be used on screen: an upright face that draws
/// text. The picker lists only such families, and `font <name>` refuses
/// the rest instead of handing the window to a fallback.
pub fn family_usable(family: &str) -> bool {
    let fonts = font_db_scan();
    fonts.base.faces().any(|f| {
        f.style == fontdb::Style::Normal
            && f.families.iter().any(|(name, _)| name == family)
            && is_text_face(&fonts.base, f.id)
    })
}

/// The shared database as scanned, whatever family is current.
fn font_db_scan() -> Arc<FontDb> {
    let slot = FONT_DB.read().unwrap_or_else(|e| e.into_inner());
    match slot.as_ref() {
        Some(fonts) => fonts.clone(),
        None => {
            drop(slot);
            font_db("")
        }
    }
}

/// `family` if its upright face is installed, else the platform
/// monospace (`""`), with a warning. One leftover `MesloLGS NF
/// Italic.ttf` made that family look installed; every row then shaped in
/// the system sans that cosmic-text falls back to, and nothing drew.
fn installed_family(family: &str) -> &str {
    if family.is_empty() || has_upright_face(&font_db(family).base, family) {
        return family;
    }
    tracing::warn!(
        family,
        "no upright face installed for this font family; using the platform monospace"
    );
    ""
}

/// Every installed monospace family with an upright face that draws
/// text, sorted, for the font picker. Read from the scan the renderer
/// already did (`FontDb::base`, flags untouched); the outline check
/// opens one file per family, once per picker.
pub fn monospace_families() -> Vec<String> {
    let fonts = font_db_scan();
    let mut v: Vec<(String, fontdb::ID)> = fonts
        .base
        .faces()
        .filter(|f| f.monospaced && f.style == fontdb::Style::Normal)
        .filter_map(|f| f.families.first().map(|(name, _)| (name.clone(), f.id)))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v.dedup_by(|a, b| a.0 == b.0);
    v.into_iter()
        .filter(|(_, id)| is_text_face(&fonts.base, *id))
        .map(|(name, _)| name)
        .collect()
}

thread_local! {
    /// Per-rayon-worker `FontSystem`. cosmic-text's `FontSystem` isn't
    /// Sync — `set_rich_text` + `shape_until_scroll` both take it as
    /// `&mut`. So instead of serialising row reshape behind a Mutex (which
    /// defeats the point of parallelising), each rayon thread keeps its
    /// own instance, cloned from `FONT_DB` and tagged with its generation.
    /// The second number is the `FONT_SYSTEMS_EPOCH` it was built in.
    static THREAD_FONT_SYSTEM: RefCell<Option<(u64, u64, FontSystem)>> = const { RefCell::new(None) };
}

/// Bumped by `renew_font_systems`: every worker builds its system afresh
/// on its next reshape, letting go of the faces and shape plans the old
/// one had loaded.
static FONT_SYSTEMS_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Run `f` with this thread's `FontSystem`, (re)building it from the
/// shared database if it's missing, from an older generation, or from
/// before the last `renew_font_systems`.
fn with_thread_font_system<R>(f: impl FnOnce(&mut FontSystem) -> R) -> R {
    THREAD_FONT_SYSTEM.with(|cell| {
        let mut slot = cell.borrow_mut();
        let current = FONT_DB_GENERATION.load(AtomicOrdering::SeqCst);
        let epoch = FONT_SYSTEMS_EPOCH.load(AtomicOrdering::SeqCst);
        if slot
            .as_ref()
            .is_some_and(|(g, e, _)| *g != current || *e != epoch)
        {
            *slot = None;
        }
        let (_, _, fs) = slot.get_or_insert_with(|| {
            let fonts = FONT_DB
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .expect("font_db() runs before any reshape");
            (fonts.generation, epoch, fonts.font_system())
        });
        f(fs)
    })
}

/// Give every rayon worker a fresh `FontSystem`, warmed like the first:
/// what the old ones loaded for glyphs seen once (a fallback face, its
/// shape plans) goes with them. Faces IDs come from the shared database,
/// so rows shaped by the old systems stay valid.
fn renew_font_systems(family: &str, slant: Style) {
    FONT_SYSTEMS_EPOCH.fetch_add(1, AtomicOrdering::SeqCst);
    prewarm_font_systems(family, slant);
}

/// `renew_font_systems` on a thread of its own: warming every worker
/// takes 10–25 ms (10 workers, Iosevka), which the event loop must not wait
/// for. A frame that reshapes meanwhile shares the workers with it.
fn renew_font_systems_in_background(family: Arc<str>, slant: Style) {
    let spawned = std::thread::Builder::new()
        .name("ply-font-renew".into())
        .spawn(move || renew_font_systems(&family, slant));
    if let Err(e) = spawned {
        // The bump alone renews them: each worker rebuilds on its next
        // reshape instead of ahead of it.
        tracing::warn!(error = %e, "font renew thread");
        FONT_SYSTEMS_EPOCH.fetch_add(1, AtomicOrdering::SeqCst);
    }
}

/// Load the faces rows will be shaped with — regular, bold, italic,
/// bold italic — so the first real frame doesn't pay for parsing them.
fn warm_faces(fs: &mut FontSystem, family: &str, slant: Style) {
    let mut probe = Buffer::new(fs, Metrics::new(14.0, 18.0));
    let base = Attrs::new().family(fam(family));
    let spans = [
        ("M", base),
        ("M", base.weight(Weight::BOLD)),
        ("M", base.style(slant)),
        ("M", base.weight(Weight::BOLD).style(slant)),
    ];
    probe.set_rich_text(fs, spans, base, Shaping::Advanced);
    probe.shape_until_scroll(fs, false);
}

/// Build (or refresh) every rayon worker's `FontSystem` and warm the
/// configured faces, so the first real reshape frame pays neither.
fn prewarm_font_systems(family: &str, slant: Style) {
    rayon::broadcast(|_| with_thread_font_system(|fs| warm_faces(fs, family, slant)));
}

/// One row's deferred shape work, captured during the serial rect-build
/// pass and consumed in parallel afterwards. Owning `text` + `spans` lets
/// the closure outlive the borrow on `pr.term` without lifetime gymnastics.
struct ReshapeTask {
    row_idx: u16,
    text: String,
    spans: Vec<SpanEntry>,
    /// Byte range and column width of every cell in `text`, in order.
    cells: Vec<CellRange>,
    new_hash: u64,
}

/// One grid cell's slice of a row's text and how many columns it owns
/// (2 for a wide character, whose continuation cell emits no text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CellRange {
    start: u32,
    end: u32,
    cols: u8,
}

/// Everything a pane row is shaped with besides its own text.
#[derive(Clone, Copy)]
struct RowShaper<'a> {
    family: &'a str,
    /// What italic cells ask for (`italic_style`).
    slant: Style,
    default_color: [u8; 3],
    cell_width: f32,
    font_size: f32,
    line_height: f32,
    /// Rescale glyphs that don't fill their cells (`PLY_GLYPH_SNAP`).
    snap: bool,
}

/// A cell whose glyphs don't add up to its columns, and the font-size
/// factor that makes them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Misfit {
    cell: usize,
    factor: f32,
}

/// Cells whose shaped advance is off their grid width by more than half
/// a pixel, from the last shape of `buffer`.
///
/// Glyph x in a row comes purely from summed advances, so one fallback
/// glyph that's wider or narrower than its cell (`…` from a proportional
/// symbol font) shifts everything after it while the bg rects and the
/// cursor stay on the grid. Glyphs covering several cells (ligatures)
/// are left alone; the main font already puts them on the grid.
fn measure_misfits(buffer: &Buffer, cells: &[CellRange], cell_width: f32) -> Vec<Misfit> {
    let mut advance = vec![0.0f32; cells.len()];
    let mut skip = vec![false; cells.len()];
    for run in buffer.layout_runs() {
        for g in run.glyphs {
            let (start, end) = (g.start as u32, g.end as u32);
            let i = cells.partition_point(|c| c.end <= start);
            let Some(cell) = cells.get(i) else { continue };
            if end > cell.end {
                // Spans several cells: exempt all of them.
                let last = cells.partition_point(|c| c.start < end);
                for s in &mut skip[i..last.max(i + 1)] {
                    *s = true;
                }
                continue;
            }
            advance[i] += g.w;
        }
    }
    let mut out = Vec::new();
    for (i, cell) in cells.iter().enumerate() {
        let w = advance[i];
        if skip[i] || w <= 0.0 {
            continue;
        }
        let expected = cell.cols as f32 * cell_width;
        if (w - expected).abs() > 0.5 {
            out.push(Misfit {
                cell: i,
                // Wide enough for powerline arrows (U+E0B0 wants ~2.1 from
                // .AlBayanPUA) and emoji/CJK that shape at ~1.2; narrow
                // enough that a broken advance can't blow a glyph up.
                factor: (expected / w).clamp(0.25, 2.5),
            });
        }
    }
    out
}

/// What shaping one row took.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct RowShapeStats {
    /// Misfit cells after the first pass (0 = no second pass ran).
    misfits: usize,
    /// Cells still off after the second pass.
    still_off: usize,
}

impl RowShaper<'_> {
    fn attrs(&self, color: [u8; 3], bold: bool, italic: bool) -> Attrs<'_> {
        let mut a = Attrs::new()
            .family(fam(self.family))
            .color(Color::rgb(color[0], color[1], color[2]));
        if bold {
            a = a.weight(Weight::BOLD);
        }
        if italic {
            a = a.style(self.slant);
        }
        a
    }

    /// Shape one row into `buffer`, then give every misfit cell its own
    /// span at a font size that makes it exactly its columns wide and
    /// shape again. Rows where everything fits take one pass.
    fn shape(
        &self,
        fs: &mut FontSystem,
        buffer: &mut Buffer,
        text: &str,
        spans: &[SpanEntry],
        cells: &[CellRange],
    ) -> RowShapeStats {
        let default_attrs = self.attrs(self.default_color, false, false);
        // A row is one line and the text area clips it, so a height bound
        // buys nothing and costs the whole row: a snapped glyph at 2.5×
        // has an ascent taller than the line, and cosmic-text drops a
        // layout line whose baseline lands below the buffer's height.
        let (w, h) = buffer.size();
        if h.is_some() {
            buffer.set_size(fs, w, None);
        }
        if spans.is_empty() {
            buffer.set_text(fs, "", default_attrs, Shaping::Basic);
            buffer.shape_until_scroll(fs, false);
            return RowShapeStats::default();
        }
        let row = self.pick_fonts(text, spans, cells);
        let (text, cells) = (row.text.as_ref(), row.cells.as_ref());
        let shaping = shaping_for(text);
        let rich = row.pieces.iter().map(|(r, a)| (&text[r.clone()], *a));
        buffer.set_rich_text(fs, rich, default_attrs, shaping);
        buffer.shape_until_scroll(fs, false);
        if !self.snap {
            return RowShapeStats::default();
        }
        let misfits = measure_misfits(buffer, cells, self.cell_width);
        if misfits.is_empty() {
            return RowShapeStats::default();
        }

        // Split each piece around the misfit cells inside it. A cell's
        // bytes never straddle two pieces (runs break between cells).
        let mut rich: Vec<(&str, Attrs)> = Vec::with_capacity(row.pieces.len() + misfits.len() * 2);
        let mut m = misfits.iter().peekable();
        for (range, attrs) in &row.pieces {
            let mut at = range.start;
            while let Some(mf) = m.peek() {
                let c = cells[mf.cell];
                let (cs, ce) = (c.start as usize, c.end as usize);
                if cs >= range.end {
                    break;
                }
                if cs > at {
                    rich.push((&text[at..cs], *attrs));
                }
                let metrics = Metrics::new(self.font_size * mf.factor, self.line_height);
                rich.push((&text[cs..ce], attrs.metrics(metrics)));
                at = ce;
                m.next();
            }
            if at < range.end {
                rich.push((&text[at..range.end], *attrs));
            }
        }
        buffer.set_rich_text(fs, rich, default_attrs, shaping);
        buffer.shape_until_scroll(fs, false);

        let still = measure_misfits(buffer, cells, self.cell_width);
        if !still.is_empty() {
            tracing::trace!(
                misfits = misfits.len(),
                still_off = still.len(),
                "glyph snap left cells off the grid"
            );
        }
        RowShapeStats {
            misfits: misfits.len(),
            still_off: still.len(),
        }
    }

    /// The row as it is shaped (`fallback`): each span's attrs, split
    /// around every cell whose cluster another face lends, and the text
    /// and cells with the clusters no font has replaced. Spans and cells
    /// cover `text` end to end and every span starts and ends on a cell.
    fn pick_fonts<'t>(
        &self,
        text: &'t str,
        spans: &[SpanEntry],
        cells: &'t [CellRange],
    ) -> ShapedRow<'t, '_> {
        let attrs: Vec<Attrs> = spans
            .iter()
            .map(|s| self.attrs(s.color, s.bold, s.italic))
            .collect();
        let plain = |attrs| ShapedRow::plain(text, cells, spans, attrs);
        if text.is_ascii() || old_fallback() {
            return plain(attrs);
        }
        // The non-ASCII cells, each with its span.
        let mut asked: Vec<(usize, usize)> = Vec::new();
        let mut queries: Vec<(&str, Attrs)> = Vec::new();
        let mut si = 0;
        for (ci, c) in cells.iter().enumerate() {
            let (cs, ce) = (c.start as usize, c.end as usize);
            while spans.get(si).is_some_and(|s| s.range.end <= cs) {
                si += 1;
            }
            let Some(s) = spans.get(si).filter(|s| s.range.start <= cs) else {
                continue;
            };
            let cluster = &text[cs..ce];
            if fallback::needs_pick(cluster) && ce <= s.range.end {
                asked.push((ci, si));
                queries.push((cluster, attrs[si]));
            }
        }
        let changed: Vec<(usize, usize, fallback::Pick)> = asked
            .into_iter()
            .zip(fallback::picks(&queries))
            .filter(|(_, p)| *p != fallback::Pick::Own)
            .map(|((ci, si), p)| (ci, si, p))
            .collect();
        if changed.is_empty() {
            return plain(attrs);
        }

        // Replacements change byte lengths: rebuild the text and cells,
        // and move every offset after a replaced cell by what it grew.
        let replaced = |ci: usize| {
            changed.iter().find_map(|(c, _, p)| match p {
                fallback::Pick::Replace(with, _) if *c == ci => Some(*with),
                _ => None,
            })
        };
        let (new_text, new_cells) = if changed
            .iter()
            .any(|(_, _, p)| matches!(p, fallback::Pick::Replace(..)))
        {
            let mut t = String::with_capacity(text.len() + 8);
            let mut nc = Vec::with_capacity(cells.len());
            let mut old_at = 0;
            for (ci, c) in cells.iter().enumerate() {
                let (cs, ce) = (c.start as usize, c.end as usize);
                t.push_str(&text[old_at..cs]);
                let start = t.len() as u32;
                t.push_str(replaced(ci).unwrap_or(&text[cs..ce]));
                nc.push(CellRange {
                    start,
                    end: t.len() as u32,
                    cols: c.cols,
                });
                old_at = ce;
            }
            t.push_str(&text[old_at..]);
            (Cow::Owned(t), Cow::Owned(nc))
        } else {
            (Cow::Borrowed(text), Cow::Borrowed(cells))
        };
        // An old byte offset on a cell boundary, in the new text.
        let moved = |old: usize| -> usize {
            let grown: isize = changed
                .iter()
                .filter(|(ci, _, _)| cells[*ci].end as usize <= old)
                .filter_map(|(ci, _, _)| {
                    let c = cells[*ci];
                    replaced(*ci).map(|w| w.len() as isize - (c.end - c.start) as isize)
                })
                .sum();
            (old as isize + grown) as usize
        };

        let mut pieces = Vec::with_capacity(spans.len() + changed.len() * 2);
        let mut ch = changed.iter().peekable();
        for (si, s) in spans.iter().enumerate() {
            let (start, end) = (moved(s.range.start), moved(s.range.end));
            let mut at = start;
            while let Some((ci, _, pick)) = ch.next_if(|(_, csi, _)| *csi == si) {
                let c = new_cells[*ci];
                let (cs, ce) = (c.start as usize, c.end as usize);
                if cs > at {
                    pieces.push((at..cs, attrs[si]));
                }
                pieces.push((cs..ce, pick.attrs(attrs[si])));
                at = ce;
            }
            if at < end {
                pieces.push((at..end, attrs[si]));
            }
        }
        ShapedRow {
            text: new_text,
            cells: new_cells,
            pieces,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Shape this thread's rows the way cosmic-text did on its own, for
    /// the before/after pictures (`fallback_pictures`).
    static OLD_FALLBACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn old_fallback() -> bool {
    OLD_FALLBACK.with(|c| c.get())
}

#[cfg(not(test))]
fn old_fallback() -> bool {
    false
}

/// A row ready for `set_rich_text`: see `RowShaper::pick_fonts`.
struct ShapedRow<'t, 'a> {
    text: Cow<'t, str>,
    cells: Cow<'t, [CellRange]>,
    pieces: Vec<(std::ops::Range<usize>, Attrs<'a>)>,
}

impl<'t, 'a> ShapedRow<'t, 'a> {
    /// The row as built, one piece per span.
    fn plain(
        text: &'t str,
        cells: &'t [CellRange],
        spans: &[SpanEntry],
        attrs: Vec<Attrs<'a>>,
    ) -> Self {
        Self {
            text: Cow::Borrowed(text),
            cells: Cow::Borrowed(cells),
            pieces: spans.iter().map(|s| s.range.clone()).zip(attrs).collect(),
        }
    }
}

/// `set_rich_text` with `Shaping::Advanced`, every non-ASCII cluster
/// shaped with the face `fallback` picked for it.
fn set_rich_pinned<'r>(
    buffer: &mut Buffer,
    fs: &mut FontSystem,
    spans: impl IntoIterator<Item = (&'r str, Attrs<'r>)>,
    default_attrs: Attrs,
) {
    let pieces = fallback::pin_spans(spans);
    buffer.set_rich_text(
        fs,
        pieces.iter().map(|(t, a)| (t.as_ref(), *a)),
        default_attrs,
        Shaping::Advanced,
    );
}

#[path = "render_fallback.rs"]
mod fallback;

/// What `Renderer::sweep` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Swept {
    /// Nothing to rebuild.
    Done,
    /// Fonts and atlas are new: the next frame must draw.
    Rebuilt,
    /// They are due, but keys are being typed: ask again soon.
    Waiting,
}

/// Keep the entries of `map` used within `age::UNUSED_FOR` of `now`.
fn retain_used<K, V>(map: &mut HashMap<K, V>, now: Instant, used: impl Fn(&V) -> Instant) {
    map.retain(|_, v| !crate::age::stale(used(v), now));
}

use ply_protocol::PaneId;
use std::borrow::Cow;
use wgpu::{
    Backends, CompositeAlphaMode, Device, DeviceDescriptor, Instance, InstanceDescriptor, LoadOp,
    MultisampleState, Operations, PresentMode, Queue, RenderPassColorAttachment,
    RenderPassDescriptor, RequestAdapterOptions, StoreOp, Surface, SurfaceConfiguration,
    TextureFormat, TextureUsages,
};
use winit::window::Window;

use crate::app::DecodedImage;
use crate::image_pipeline::{GpuImage, ImageDraw, ImagePipeline};
use crate::palette::{self, ThemeColors};
use crate::quad::{QuadPipeline, Rect};
use crate::selection::Selection;

pub struct Renderer {
    surface: Surface<'static>,
    /// What `surface` needs kept alive when it was made on an X connection
    /// of its own (see `private_x11_surface`).
    _surface_conn: SurfaceConn,
    device: Device,
    queue: Queue,
    config: SurfaceConfiguration,

    font_system: FontSystem,
    swash_cache: SwashCache,
    /// Configured font family; empty = platform monospace default.
    family: Arc<str>,
    /// The style italic cells shape in for `family` (`italic_style`).
    slant: Style,
    viewport: Viewport,
    /// What `atlas` is rebuilt from (`sweep`).
    glyph_cache: Cache,
    color_mode: glyphon::ColorMode,
    atlas: TextAtlas,
    text_renderer: TextRenderer,
    /// When `font_system`, the workers' systems and `atlas` were last
    /// built: `sweep` builds them afresh once this is a day old, so what
    /// they loaded or rasterised for text gone from the screen goes too.
    text_built: Instant,

    quads: QuadPipeline,
    /// Rects drawn *above* the text: the cursor block / bar / underline /
    /// hollow outline and the copy-mode outline. Keeping the cursor out of
    /// the per-row text means a blink or a cursor move never reshapes a
    /// row; only this small overlay changes.
    overlay_quads: QuadPipeline,
    overlay_rects: Vec<Rect>,
    /// The glyph under a block cursor, re-rendered in the cell's bg colour
    /// on top of the block (reverse video). One cell, shaped on the fly.
    cursor_text: TextRenderer,
    cursor_buffer: Buffer,
    /// Pixel origin of `cursor_buffer` this frame, if a glyph is drawn.
    cursor_glyph: Option<(f32, f32)>,
    image_pipeline: ImagePipeline,
    /// GPU textures for decoded Kitty graphics-protocol images. Keyed by
    /// `(pane, image_id)` so re-transmits of the same id replace the
    /// previous upload's texture, and pane teardown can evict in one shot.
    /// With each, when it was last drawn: one off screen for a day goes
    /// (`sweep`), and uploads again from `decoded_images` if it is shown.
    image_textures: HashMap<(PaneId, u32), (GpuImage, Instant)>,

    pane_state: HashMap<PaneId, PaneRenderState>,
    /// The peek's rows (`update_pane` with a crop), and its card's text
    /// with what it was shaped from. Only while a peek is on screen: the
    /// first frame without one drops both.
    peek_state: Option<PaneRenderState>,
    peek_card: Option<(Buffer, String)>,
    palette_buffer: Buffer,
    finder_buffer: Buffer,
    preview_buffer: Buffer,
    which_key_buffer: Buffer,
    /// One buffer per collapsed stack bar, rebuilt every frame (cheap:
    /// a few words each, and only when stacks exist).
    bar_buffers: Vec<Buffer>,
    help_buffer: Buffer,
    title_buffer: Buffer,
    title_last: String,
    /// The band under the strip that stays up while saved sessions are
    /// locked (`set_banner`), and its text as last shaped.
    banner: Option<String>,
    banner_buffer: Buffer,
    banner_last: String,
    /// Last composed which-key sheet (+ width), so it is only reshaped
    /// when the level or the window width changes.
    which_key_last: String,
    /// The hidden tab bar's stand-ins: the tabs / notice card and the
    /// bottom-right mode badge, each reshaped only when its text changes.
    popup_buffer: Buffer,
    popup_last: String,
    badge_buffer: Buffer,
    badge_last: String,
    /// The toast stack, reshaped only when its text or width changes,
    /// and where each toast was drawn last frame, for `toast_at`.
    toast_buffer: Buffer,
    toast_last: String,
    toast_bounds: Vec<(Option<PaneId>, [f32; 4])>,
    /// The tab sidebar, reshaped only when its text or size changes.
    sidebar_buffer: Buffer,
    sidebar_last: String,
    /// This frame draws the window's background as rects round the
    /// sidebar's panel and clears to nothing (`window_bg_around`).
    bg_cut: bool,
    /// `[window] tab_bar`.
    tab_bar: TabBar,

    scale_factor: f32,
    logical_font_size: f32,
    logical_line_height: f32,
    font_size: f32,
    line_height: f32,
    cell_width: f32,
    padding: f32,
    /// Configured padding in logical px (`[window] padding`).
    padding_logical: f32,
    /// Above and below the grid, physical and logical px
    /// (`[window] padding_y`).
    padding_y: f32,
    padding_y_logical: f32,
    /// Space the native title bar takes when the traffic lights share
    /// the strip: left of the first chip, and the strip's minimum height.
    /// Logical points and their physical-pixel form.
    chrome_left_logical: f32,
    chrome_top_logical: f32,
    chrome_left: f32,
    chrome_top: f32,
    theme: ThemeColors,
    /// Rendered tab rectangles from the last frame. Each entry is
    /// `(session_name, [x, y, w, h])` in physical pixels. Populated
    /// every frame the title strip draws; queried by the mouse
    /// handler via `tab_at(px, py)` for click-to-switch.
    tab_bounds: Vec<(String, [f32; 4])>,

    rects: Vec<Rect>,
    /// `true` when the surface format is sRGB-encoded; tells the quad
    /// shader to convert sRGB→linear before writing so the round-trip
    /// nets to the configured color.
    apply_srgb: bool,
    /// A resize arrived since the last `surface.configure`.
    surface_dirty: bool,
    /// The last frame came back `suboptimal`: the swapchain no longer
    /// matches the window (Mesa's X11 WSI says so when the window was
    /// resized under it). The app checks the window's size when it sees
    /// this; see `take_suboptimal`.
    surface_suboptimal: bool,
    /// Scroll bounds of the help overlay as of the last frame, so the app
    /// can clamp ↑↓/PgUp/PgDn/wheel input without re-running layout.
    pub help_scroll_max: usize,
    pub help_page_rows: usize,
    /// Number of hits in the last search render, so the app can clamp the
    /// result cursor.
    pub help_hit_count: usize,
    /// Body scroll while searching. Owned here (not by the app) because it
    /// follows the cursor and only the renderer knows how tall each hit is.
    help_search_scroll: usize,
    /// Diagnostics (`PLY_LATENCY=1`): rows walked / replayed this frame.
    stat_rows_walked: u32,
    stat_rows_cached: u32,
    stat_rows_walked_why: u32,
    stat_reshape_us: u64,
    stat_rows_reshaped: u32,
}

const PADDING_LOGICAL: f32 = 4.0;
const PADDING_Y_LOGICAL: f32 = 0.0;

/// Toggle for the "boring terminal" reduced-feature render path. When
/// `PLY_DIAL_BACK=1` is set, the renderer skips every cosmetic / optimization
/// layer added beyond the core "cell grid + glyph" — title strip, which-key sheet,
/// `+1px` cell bg bleed, faint-blend, copy-mode cursor outline. Lets us
/// A/B against another terminal to figure out which layer is masking a bug
/// in the cell pipeline.
/// Shaping policy for pane rows. `PLY_SHAPING=advanced` forces HarfBuzz
/// everywhere; `basic` forces the cheap shaper; the default (`auto`) uses
/// Basic for pure-ASCII rows — no ligatures, no complex scripts, nothing
/// HarfBuzz would change — and Advanced for anything else (emoji, CJK,
/// combining marks, box drawing mixes).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ShapingPolicy {
    Auto,
    Basic,
    Advanced,
}

static SHAPING_POLICY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);

/// The size to configure the surface for on the next frame, if a
/// configure is due: a new size, or the one it has when `force`d. At
/// least 1×1, which wgpu requires.
pub fn surface_configure(
    current: (u32, u32),
    size: winit::dpi::PhysicalSize<u32>,
    force: bool,
) -> Option<(u32, u32)> {
    let want = (size.width.max(1), size.height.max(1));
    (force || want != current).then_some(want)
}

/// `[font] ligatures` → Advanced everywhere; off → Auto. `PLY_SHAPING`
/// overrides both for measurements.
pub fn set_ligatures(on: bool) {
    let v = match std::env::var("PLY_SHAPING").ok().as_deref() {
        Some("basic") => 1,
        Some("advanced") => 2,
        Some("auto") => 0,
        _ => {
            if on {
                2
            } else {
                0
            }
        }
    };
    SHAPING_POLICY.store(v, std::sync::atomic::Ordering::Relaxed);
}

fn shaping_policy() -> ShapingPolicy {
    match SHAPING_POLICY.load(std::sync::atomic::Ordering::Relaxed) {
        1 => ShapingPolicy::Basic,
        2 => ShapingPolicy::Advanced,
        _ => ShapingPolicy::Auto,
    }
}

fn shaping_for(text: &str) -> Shaping {
    match shaping_policy() {
        ShapingPolicy::Basic => Shaping::Basic,
        ShapingPolicy::Advanced => Shaping::Advanced,
        ShapingPolicy::Auto => {
            if text.is_ascii() {
                Shaping::Basic
            } else {
                Shaping::Advanced
            }
        }
    }
}

static SHAPE_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SHAPE_CHARS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SHAPE_SPANS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// cosmic-text family for a configured name (empty = monospace default).
fn fam(name: &str) -> Family<'_> {
    if name.is_empty() {
        Family::Monospace
    } else {
        Family::Name(name)
    }
}

/// `PLY_LATENCY=1`: per-stage frame timing. Read once.
fn latency_trace() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var_os("PLY_LATENCY").is_some())
}

fn dial_back() -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| std::env::var_os("PLY_DIAL_BACK").is_some())
}

/// `PLY_GLYPH_SNAP=off` skips rescaling glyphs that don't fill their
/// cells (`RowShaper::shape`'s second pass), for A/B against the raw
/// shaper advances. On by default.
fn glyph_snap() -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| std::env::var("PLY_GLYPH_SNAP").as_deref() != Ok("off"))
}

/// One pane to render this frame.
pub struct PaneRender<'a> {
    pub id: PaneId,
    /// Cell-space rect within the window grid.
    pub cell_rect: ply_mux::Rect,
    /// The tiled slot the pane shows in: `cell_rect` plus the title bars
    /// of its stack, if it heads one. The dividers go round slots, not
    /// round a stack's content alone. A float's is its `cell_rect`.
    pub slot_rect: ply_mux::Rect,
    pub term: &'a ply_term::Term,
    pub selection: Option<&'a Selection>,
    pub is_focused: bool,
    /// Optional user-set label for the pane.
    pub name: Option<&'a str>,
    /// Search matches to paint, viewport-relative `(row, col, len,
    /// is_current)`.
    pub highlights: &'a [(u16, u16, u16, bool)],
    /// Drawn above the tiled panes with an opaque background and a border.
    pub floating: bool,
    /// Vim copy-mode cursor position (col, row) when the app is in
    /// `Mode::Copy` and this pane has focus. The renderer draws a high-
    /// contrast outline at that cell so the user sees their motion keys
    /// take effect even before they start a visual selection.
    pub copy_cursor: Option<(u16, u16)>,
}

/// One entry of the tab bar.
pub struct TabLabel {
    pub name: String,
    pub active: bool,
    /// Its most urgent pane mark (`marks`), drawn after the name.
    pub mark: Option<ply_protocol::Mark>,
}

/// A collapsed stack member's one-row title bar.
pub struct StackBarRender {
    pub rect: ply_mux::Rect,
    pub label: String,
    /// "2/3": position within the stack.
    pub position: String,
}

pub struct WindowRender<'a> {
    /// Attached session name. None when not yet attached (early-attach gap).
    pub session: Option<&'a str>,
    /// Windows (tabs) of the attached session, in order. The active one
    /// gets the accent. Empty falls back to a single tab named after the
    /// session.
    pub tabs: &'a [TabLabel],
    /// Active window state shown in the strip meta.
    pub sync: bool,
    /// The active tab is in dwm master tiling.
    pub master: bool,
    /// Its master column's pane count; the chip shows it when not one.
    pub masters: u16,
    pub zoomed: bool,
    /// Path of the first file staged via copy-mode `d` for the two-file
    /// diff. Shown in the title strip so the user has a visible marker
    /// that they've selected one and what it was.
    pub diff_staged: Option<&'a str>,
    /// Active key mode (zellij-style), shown in the strip so the user knows
    /// their keys aren't going to the shell right now.
    pub key_mode: Option<&'a str>,
    /// Title bars of collapsed stack members.
    pub stack_bars: &'a [StackBarRender],
    /// A daemon refusal, shown on the strip's right for a few seconds
    /// (in the popup when the bar is hidden).
    pub notice: Option<&'a str>,
    /// With the bar hidden: show the session and its tabs in the popup
    /// (the tab just changed, or a ⌘t / ⌘s sheet is up).
    pub tab_popup: bool,
    /// `key_mode` stays until Esc (resize, move, locked) rather than
    /// taking one letter; a hidden bar badges it bottom-right.
    pub sticky_mode: bool,
    /// With `tab_bar = "sidebar"`: the ⌘t / ⌘s group's sessions ▸ tabs
    /// list down the left edge.
    pub sidebar: Option<SidebarOverlay<'a>>,
    /// Every pane mark in every session, counted (`marks::Tally::parts`):
    /// the corner badge shows them, whatever the bar.
    pub marks: &'a [(String, ply_protocol::Mark)],
    /// The notices this window shows as toasts, newest first
    /// (`crate::toast`): stacked top right over the panes.
    pub toasts: &'a [ToastView<'a>],
}

/// The peek (`crate::peek`): a panel over the panes with another pane's
/// replica in it, or the picker of panes.
pub struct PeekOverlay<'a> {
    pub layout: crate::peek::Layout,
    pub card: crate::peek::Card,
    /// The pane on show: its replica, borrowed, and the crop of it the
    /// screen shows. `None` while picking.
    pub view: Option<PeekView<'a>>,
}

pub struct PeekView<'a> {
    pub pane: PaneId,
    pub term: &'a ply_term::Term,
    pub crop: crate::peek::Crop,
}

/// One toast: a notice's title, body and place (`notify::toast_text`),
/// each wrapped to the card by `compose_toasts`, and the pane it
/// came from, which a click on it goes to.
#[derive(Debug, Clone, Copy)]
pub struct ToastView<'a> {
    pub pane: PaneId,
    pub title: &'a str,
    pub place: &'a str,
    pub body: &'a str,
    pub tone: crate::toast::Tone,
}

/// What a click on the toasts hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastHit {
    /// A toast: go to its pane.
    Pane(PaneId),
    /// The `Esc dismiss` line: take them all down.
    Dismiss,
}

/// One line of the sidebar's tree.
pub struct SidebarItem<'a> {
    /// `None` for a session, else the tab's 0-based index.
    pub tab: Option<usize>,
    /// The session's name, or the tab's (empty when unnamed).
    pub name: &'a str,
    /// This window's session or active tab.
    pub current: bool,
    /// A tab's program, dim at the row's right.
    pub process: &'a str,
    /// The session is running; a session row that isn't says "saved".
    pub running: bool,
    /// The row's name being edited in place: the field's text and its
    /// cursor (a byte offset).
    pub edit: Option<(&'a str, usize)>,
    /// A tab's mark, a session's count (`sidebar::Row::marks`).
    pub marks: &'a [(String, ply_protocol::Mark)],
    /// Another computer's row (⌘o's `[remote] hosts`): a host, one of
    /// its sessions (`tab` is `Some`, with no number to show), or a host
    /// that can't be reached (`running` false), dim.
    pub remote: bool,
}

/// The tab sidebar (`sidebar.rs`): a panel floating over the grid's top
/// left corner, like the which-key sheet never taking rows from it.
pub struct SidebarOverlay<'a> {
    /// The group, as the which-key sheet would title it: `⌘T  tabs`.
    pub title: &'a str,
    /// The search text while searching.
    pub query: Option<&'a str>,
    /// The rows on show, in order.
    pub items: &'a [SidebarItem<'a>],
    /// Index into `items` of the highlighted row.
    pub selected: usize,
    /// Its foot: what the highlighted row is and the keys that work on
    /// it, or the one prompt the next key answers.
    pub foot: &'a [crate::sidebar::FootLine],
}

/// Optional palette overlay drawn at the bottom of the window.
pub struct PaletteOverlay<'a> {
    pub text: &'a str,
    /// Char-index of the cursor within `text` (post-prompt).
    pub cursor_col: usize,
    pub error: Option<&'a str>,
}

/// Where the key hint goes this frame.
struct WkLayout {
    panel_y: f32,
    panel_h: f32,
}

/// The key hint: one row laid over the bottom of the grid while a
/// prefix is pending (`crate::hint`). It never reserves grid rows — the
/// shell must not reflow because ⌘ paused — so the renderer clips pane
/// text out from under it instead. The row is already fitted to
/// `Renderer::hint_cols`; it is drawn as given, never wrapped.
pub struct WhichKeyOverlay<'a> {
    pub segs: &'a [(String, crate::hint::Style)],
}

/// One entry in the help sidebar: a section of the help (`Type`, `Shared
/// keys`, `Ply keys`) or a group in one (`panes  cmd+p`).
pub struct HelpCategory<'a> {
    pub title: &'a str,
    /// A group: drawn indented under its section.
    pub nested: bool,
    /// Matches inside this category for the live query (all rows when
    /// the query is empty).
    pub count: usize,
}

impl<'a> HelpCategory<'a> {
    pub fn of(c: &'a crate::help::Category) -> Self {
        HelpCategory {
            title: &c.title,
            nested: c.nested,
            count: c.count,
        }
    }
}

impl<'a> HelpRow<'a> {
    /// A row of the app's `help::view`; `tagged` shows its category (while
    /// searching, when rows come from every category).
    pub fn of(r: &'a crate::help::ViewRow, v: &'a crate::help::HelpView, tagged: bool) -> Self {
        HelpRow {
            key: &r.key,
            desc: &r.desc,
            category: tagged.then(|| v.categories[r.category].title.as_str()),
            key_hl: &r.key_hl,
            desc_hl: &r.desc_hl,
        }
    }
}

/// One body row of the help modal, already filtered/ranked by the app.
pub struct HelpRow<'a> {
    pub key: &'a str,
    pub desc: &'a str,
    /// Category tag, shown dim on the row while a search is active.
    pub category: Option<&'a str>,
    /// Char indices in `key` / `desc` the fuzzy pattern matched.
    pub key_hl: &'a [usize],
    pub desc_hl: &'a [usize],
}

pub struct HelpOverlay<'a> {
    /// Live fuzzy query (fzf-style: space-separated atoms all must match).
    pub query: &'a str,
    /// Sidebar entries, in display order.
    pub categories: &'a [HelpCategory<'a>],
    /// Highlighted sidebar entry. Ignored while `query` is non-empty —
    /// search spans every category.
    pub selected: usize,
    /// Body rows: the selected category's chips, or the ranked matches.
    pub rows: &'a [HelpRow<'a>],
    /// Total chips across every category (for the header count).
    pub total: usize,
    /// First visible body row while browsing. The renderer clamps this
    /// against what fits and publishes the bound via `help_scroll_max`.
    pub scroll: usize,
    /// Selected hit while searching; it expands to show its full text and
    /// the list scrolls to keep it in view.
    pub cursor: usize,
}

/// Finder overlay (file picker, move-pane picker, …). Rendered as a centered
/// popup card on top of any panes. Only one of palette / finder is active at
/// a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinderKindHint {
    Files,
    Ripgrep,
    /// Sessions and their tabs, where a pane can go.
    MovePane,
    Themes,
    Fonts,
    /// Shell history: the command, then a red exit badge and the directory.
    History,
    /// Directories, styled like file paths.
    Dirs,
    /// The inline pane / tab rename editor: an input, no list.
    Rename,
}

pub struct FinderOverlay<'a> {
    pub kind: FinderKindHint,
    pub kind_label: &'a str, // "files", "rg", "move pane to"
    pub input: &'a str,
    pub cursor_col: usize,
    /// Visible rows of result text, top-to-bottom. The element at index
    /// `selected_visible` is the highlighted row.
    pub visible: Vec<&'a str>,
    pub selected_visible: usize,
    pub total_matches: usize,
    pub total_items: usize,
    /// `Some("tab" | "pane")` while the rename editor is up: the renderer
    /// prefixes the input with "rename <kind> →".
    pub rename_kind: Option<&'a str>,
    /// Per-row hint shown beneath the input (chord cheat sheet). Optional.
    pub footer: Option<&'a str>,
    /// `true` while a background worker is still populating `visible`.
    /// Triggers the "scanning…" placeholder instead of "no matches".
    pub pending: bool,
    /// Short display string for *where* this picker is operating — usually
    /// the cwd for files/rg. Shown above the prompt so the user knows what
    /// they're searching against. `None` skips the line entirely (sessions).
    pub location: Option<&'a str>,
    /// Preview of the highlighted item (file head / rg context), shown in
    /// a column to the right of the list.
    pub preview: Option<&'a str>,
}

/// A surface on `window` and an adapter that can draw to it, from
/// `backends` only; `None` when they have no surface or adapter for it.
async fn gpu_adapter(
    window: &Arc<Window>,
    backends: Backends,
) -> Option<(wgpu::Surface<'static>, wgpu::Adapter, SurfaceConn)> {
    let instance = Instance::new(InstanceDescriptor {
        backends,
        ..Default::default()
    });
    let own = if backends.contains(Backends::GL) {
        None
    } else {
        private_x11_surface(&instance, window)
    };
    let (surface, conn) = match own {
        Some(found) => found,
        // With no driver for any of `backends` (no Vulkan ICD at all),
        // there is no surface either: that is "none here", not a failure.
        None => match instance.create_surface(window.clone()) {
            Ok(s) => (s, SurfaceConn::default()),
            Err(e) => {
                tracing::warn!(?backends, error = %e, "no surface");
                return None;
            }
        },
    };
    let adapter = instance
        .request_adapter(&RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        })
        .await;
    adapter.map(|a| (surface, a, conn))
}

/// What a surface made by `private_x11_surface` needs kept alive: the
/// window it draws to and the loaded Xlib. Its X connection is never
/// closed: a renderer lives as long as its window's process, and closing
/// it before the surface is gone (an early return in `Renderer::new`
/// drops locals in an order nobody should have to think about) would pull
/// the display out from under Mesa. Empty for an ordinary surface.
#[derive(Default)]
struct SurfaceConn {
    #[cfg(target_os = "linux")]
    _x11: Option<(x11_dl::xlib::Xlib, Arc<Window>)>,
}

/// On X11, the Vulkan surface gets an X connection of its own. Mesa's
/// WSI runs a thread per swapchain ("WSI swapchain event") that blocks in
/// `xcb_wait_for_special_event` on the surface's connection whenever a
/// present is outstanding, and while it waits it is the thread reading
/// that socket. On winit's connection that means a key press or a
/// ConfigureNotify can be read into xcb's queue by Mesa's thread, and the
/// event loop's epoll, woken by the same bytes, finds the socket drained
/// and sleeps on with the event queued until something else wakes it:
/// letters arriving late, a window drawn at its old size for minutes after
/// dwm resized it. On a connection of its own Mesa reads only its own
/// Present events. `None` off X11 or if the connection can't be had; the
/// caller then shares winit's, as before.
#[cfg(target_os = "linux")]
fn private_x11_surface(
    instance: &Instance,
    window: &Arc<Window>,
) -> Option<(wgpu::Surface<'static>, SurfaceConn)> {
    use wgpu::rwh::{
        HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle, XlibDisplayHandle,
    };
    let RawDisplayHandle::Xlib(shared) = window.display_handle().ok()?.as_raw() else {
        return None;
    };
    let raw_window = window.window_handle().ok()?.as_raw();
    if !matches!(raw_window, RawWindowHandle::Xlib(_)) {
        return None;
    }
    let xlib = x11_dl::xlib::Xlib::open().ok()?;
    // SAFETY: `$DISPLAY`, as winit opened it; winit has already called
    // XInitThreads, which covers every display opened after it.
    let dpy = std::ptr::NonNull::new(unsafe { (xlib.XOpenDisplay)(std::ptr::null()) })?;
    let conn = SurfaceConn {
        _x11: Some((xlib, window.clone())),
    };
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: RawDisplayHandle::Xlib(XlibDisplayHandle::new(
            Some(dpy.cast()),
            shared.screen,
        )),
        raw_window_handle: raw_window,
    };
    // SAFETY: the display and the window both outlive the surface: the
    // display is never closed, and `conn` holds the window for as long as
    // the renderer holds the surface.
    match unsafe { instance.create_surface_unsafe(target) } {
        Ok(surface) => {
            tracing::info!("surface on its own X connection");
            Some((surface, conn))
        }
        Err(e) => {
            tracing::warn!(error = %e, "no surface on a private X connection; sharing winit's");
            None
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn private_x11_surface(
    _instance: &Instance,
    _window: &Arc<Window>,
) -> Option<(wgpu::Surface<'static>, SurfaceConn)> {
    None
}

/// BGRA as before wherever the surface offers it (Vulkan, Metal); RGBA
/// where only that is offered (some OpenGL drivers). sRGB-encoded unless
/// `PLY_SURFACE=plain` asked for no conversion. The shaders write the
/// same values into either order; wgpu swizzles.
fn pick_surface_format(offered: &[TextureFormat], plain: bool) -> TextureFormat {
    let wanted: [TextureFormat; 2] = if plain {
        [TextureFormat::Bgra8Unorm, TextureFormat::Rgba8Unorm]
    } else {
        [TextureFormat::Bgra8UnormSrgb, TextureFormat::Rgba8UnormSrgb]
    };
    wanted
        .into_iter()
        .find(|f| offered.contains(f))
        .unwrap_or(wanted[0])
}

impl Renderer {
    pub async fn new(
        window: Arc<Window>,
        logical_font_size: f32,
        logical_line_height: f32,
        family: &str,
        theme: ThemeColors,
    ) -> Result<Self> {
        let family: Arc<str> = Arc::from(installed_family(family));
        let slant = italic_style(&family);
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let scale_factor = window.scale_factor() as f32;
        let font_size = logical_font_size * scale_factor;
        let line_height = logical_line_height * scale_factor;
        let padding = PADDING_LOGICAL * scale_factor;

        // Vulkan, Metal or DX12 first (`WGPU_BACKEND` overrides, e.g.
        // `gl` to try the fallback on purpose). A Linux box without a
        // Vulkan driver (an old GPU, a VM, a bare X server) still has
        // OpenGL: try that before giving up.
        let first = wgpu::util::backend_bits_from_env().unwrap_or(Backends::PRIMARY);
        let (surface, adapter, surface_conn) = match gpu_adapter(&window, first).await {
            Some(found) => found,
            None if cfg!(target_os = "linux") && first != Backends::GL => {
                tracing::warn!(backends = ?first, "no GPU adapter; falling back to OpenGL");
                gpu_adapter(&window, Backends::GL)
                    .await
                    .context("no compatible adapter (no Vulkan, and no OpenGL)")?
            }
            None => anyhow::bail!("no compatible adapter"),
        };
        tracing::info!(backend = ?adapter.get_info().backend, gpu = %adapter.get_info().name, "renderer");

        let (device, queue) = adapter
            .request_device(
                &DeviceDescriptor {
                    label: Some("ply-device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::default(),
                    memory_hints: wgpu::MemoryHints::Performance,
                },
                None,
            )
            .await
            .context("request device")?;

        // Default is sRGB-encoded surface, which means writes to the texture
        // go through a linear→sRGB encode and any sampler reads back through
        // sRGB→linear. Glyphon and our quad shader both pre-convert (sRGB→
        // linear) before writing so the round-trip nets to "displayed color
        // matches the configured RGB". On a wide-gamut macOS display the
        // OS color-management layer can sometimes interpret this incorrectly,
        // squashing mid-luminance colors. `PLY_SURFACE=plain` swaps to
        // `Bgra8Unorm` (no auto-conversion) and skips the pre-conversions —
        // useful for diagnosing whether the gamma pipeline is misbehaving on
        // a given monitor.
        let plain_surface = std::env::var_os("PLY_SURFACE")
            .map(|v| v.to_ascii_lowercase())
            .map(|v| v == "plain" || v == "linear" || v == "unorm")
            .unwrap_or(false);
        let caps = surface.get_capabilities(&adapter);
        let surface_format = pick_surface_format(&caps.formats, plain_surface);
        // Pick a composite alpha mode the surface actually offers. We prefer
        // PreMultiplied for transparency; if not advertised, fall back to
        // Opaque (which silently disables transparency on this platform).
        let alpha_mode = if theme.bg_opacity < 1.0
            && caps
                .alpha_modes
                .contains(&CompositeAlphaMode::PreMultiplied)
        {
            CompositeAlphaMode::PreMultiplied
        } else if theme.bg_opacity < 1.0
            && caps
                .alpha_modes
                .contains(&CompositeAlphaMode::PostMultiplied)
        {
            CompositeAlphaMode::PostMultiplied
        } else {
            CompositeAlphaMode::Opaque
        };
        // Mailbox never blocks the event loop on vblank (a new frame
        // simply replaces the queued one), which is what keeps typing
        // responsive while a pane is flooding. Fall back to Fifo where
        // the backend doesn't offer it, but with a one-frame queue so
        // input-to-pixel stays short.
        let present_mode = if caps.present_modes.contains(&PresentMode::Mailbox) {
            PresentMode::Mailbox
        } else {
            PresentMode::Fifo
        };
        tracing::info!(?present_mode, "surface present mode");
        let config = SurfaceConfiguration {
            usage: TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 1,
        };
        surface.configure(&device, &config);

        let mut font_system = font_db(&family).font_system();
        warm_faces(&mut font_system, &family, slant);
        // Pre-warm each rayon worker's thread-local FontSystem here so the
        // first reshape-heavy frame (often doom-emacs / lazyvim startup)
        // doesn't stall while N workers build systems and parse faces.
        prewarm_font_systems(&family, slant);
        let swash_cache = SwashCache::new();
        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        // Glyphon needs to know whether to do sRGB→linear conversion in its
        // vertex shader. Match the surface format: sRGB texture → Accurate
        // (do conversion); plain texture → Web (skip conversion, write the
        // 8-bit values straight through to what the display expects).
        let color_mode = if plain_surface {
            glyphon::ColorMode::Web
        } else {
            glyphon::ColorMode::Accurate
        };
        let mut atlas =
            TextAtlas::with_color_mode(&device, &queue, &cache, surface_format, color_mode);
        let text_renderer =
            TextRenderer::new(&mut atlas, &device, MultisampleState::default(), None);

        let cell_width = estimate_cell_width(&mut font_system, font_size, line_height, &family);
        let quads = QuadPipeline::new(&device, surface_format);
        let overlay_quads = QuadPipeline::new(&device, surface_format);
        let cursor_text = TextRenderer::new(&mut atlas, &device, MultisampleState::default(), None);
        let image_pipeline = ImagePipeline::new(&device, surface_format);
        let palette_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let finder_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let preview_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let which_key_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let help_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let title_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let banner_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let cursor_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let popup_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let badge_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let toast_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        let sidebar_buffer = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));

        Ok(Self {
            surface,
            _surface_conn: surface_conn,
            device,
            queue,
            config,
            font_system,
            swash_cache,
            family,
            slant,
            viewport,
            glyph_cache: cache,
            color_mode,
            atlas,
            text_renderer,
            text_built: Instant::now(),
            quads,
            overlay_quads,
            overlay_rects: Vec::new(),
            cursor_text,
            cursor_buffer,
            cursor_glyph: None,
            image_pipeline,
            image_textures: HashMap::new(),
            pane_state: HashMap::new(),
            peek_state: None,
            peek_card: None,
            palette_buffer,
            finder_buffer,
            preview_buffer,
            which_key_buffer,
            bar_buffers: Vec::new(),
            help_buffer,
            title_buffer,
            title_last: String::new(),
            banner: None,
            banner_buffer,
            banner_last: String::new(),
            which_key_last: String::new(),
            popup_buffer,
            popup_last: String::new(),
            badge_buffer,
            badge_last: String::new(),
            toast_buffer,
            toast_last: String::new(),
            toast_bounds: Vec::new(),
            sidebar_buffer,
            sidebar_last: String::new(),
            bg_cut: false,
            tab_bar: TabBar::default(),
            surface_dirty: false,
            surface_suboptimal: false,
            help_scroll_max: 0,
            help_page_rows: 0,
            help_hit_count: 0,
            help_search_scroll: 0,
            stat_rows_walked: 0,
            stat_rows_cached: 0,
            stat_rows_walked_why: 0,
            stat_reshape_us: 0,
            stat_rows_reshaped: 0,
            scale_factor,
            logical_font_size,
            logical_line_height,
            font_size,
            line_height,
            cell_width,
            padding,
            padding_logical: PADDING_LOGICAL,
            padding_y: PADDING_Y_LOGICAL * scale_factor,
            padding_y_logical: PADDING_Y_LOGICAL,
            chrome_left_logical: 0.0,
            chrome_top_logical: 0.0,
            chrome_left: 0.0,
            chrome_top: 0.0,
            theme,
            tab_bounds: Vec::new(),
            rects: Vec::new(),
            apply_srgb: !plain_surface,
        })
    }

    /// `[window] padding` and `padding_y`: logical px between the
    /// window's sides and the grid, and between its top / bottom and the
    /// grid.
    pub fn set_padding(&mut self, side: f32, vertical: f32) {
        self.padding_logical = side.max(0.0);
        self.padding = self.padding_logical * self.scale_factor;
        self.padding_y_logical = vertical.max(0.0);
        self.padding_y = self.padding_y_logical * self.scale_factor;
    }

    /// What the native title bar reserves, in logical points: the right
    /// edge of the traffic lights and the bar's height. Zero when the
    /// strip has the top edge to itself.
    pub fn set_chrome_inset(&mut self, left: f32, top: f32) {
        self.chrome_left_logical = left.max(0.0);
        self.chrome_top_logical = top.max(0.0);
        self.chrome_left = self.chrome_left_logical * self.scale_factor;
        self.chrome_top = self.chrome_top_logical * self.scale_factor;
    }

    /// `[window] tab_bar`. The grid may gain or lose a strip's worth of
    /// rows (not between hidden and sidebar, both overlays), so the
    /// caller compares `grid_size` and resizes the window's grid on the
    /// daemon.
    pub fn set_tab_bar(&mut self, tab_bar: TabBar) {
        if self.tab_bar != tab_bar {
            // The strip's buffer is sized to where it starts, which
            // moves with it.
            self.clear_chrome_text();
        }
        self.tab_bar = tab_bar;
    }

    pub fn tab_bar(&self) -> TabBar {
        self.tab_bar
    }

    /// The band that says saved sessions are locked, `None` for none. It
    /// takes a row from the grid rather than covering one, so the caller
    /// compares `grid_size` and resizes the window's grid on the daemon,
    /// as for `set_tab_bar`.
    /// Returns whether it changed: the caller redraws only then.
    pub fn set_banner(&mut self, text: Option<String>) -> bool {
        let changed = self.banner != text;
        self.banner = text;
        changed
    }

    /// A press at this y lands on chrome that moves the window rather
    /// than on the grid: the strip (where it isn't a tab), and the band
    /// the traffic lights sit in.
    pub fn drags_window(&self, py: f32) -> bool {
        self.chrome().drags(py)
    }

    /// This frame's chrome geometry. `PLY_DIAL_BACK` draws no strip and
    /// reserves nothing, as it always has.
    fn chrome(&self) -> Chrome {
        let off = dial_back();
        Chrome {
            width: self.config.width as f32,
            height: self.config.height as f32,
            padding: self.padding,
            padding_y: self.padding_y,
            cell: (self.cell_width, self.line_height),
            lights: if off { 0.0 } else { self.chrome_top },
            tab_bar: if off { TabBar::Hidden } else { self.tab_bar },
            banner: if off || self.banner.is_none() {
                0.0
            } else {
                self.line_height + self.padding
            },
        }
    }

    /// Top of grid row 0, in physical px.
    fn grid_top(&self) -> f32 {
        self.chrome().grid_top()
    }

    pub fn set_scale_factor(&mut self, sf: f32) {
        if (sf - self.scale_factor).abs() < f32::EPSILON {
            return;
        }
        self.scale_factor = sf;
        self.font_size = self.logical_font_size * sf;
        self.line_height = self.logical_line_height * sf;
        self.padding = self.padding_logical * sf;
        self.padding_y = self.padding_y_logical * sf;
        self.chrome_left = self.chrome_left_logical * sf;
        self.chrome_top = self.chrome_top_logical * sf;
        self.cell_width = estimate_cell_width(
            &mut self.font_system,
            self.font_size,
            self.line_height,
            &self.family,
        );
        // Drop per-pane buffers — they'll be recreated with new metrics next frame.
        self.pane_state.clear();
        self.palette_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.finder_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.which_key_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.popup_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.badge_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.toast_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.sidebar_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.help_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.title_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.banner_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.cursor_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.preview_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.clear_chrome_text();
    }

    /// Record a new surface size. The actual `surface.configure` happens
    /// lazily at the top of the next frame, so a live window drag (dozens
    /// of `Resized` events per second) costs one reconfigure per drawn
    /// frame instead of one per event.
    pub fn resize(&mut self, size: winit::dpi::PhysicalSize<u32>) {
        self.set_surface_size(size, false);
    }

    /// As `resize`, but configure the surface on the next frame even at
    /// the size it has: `ply window heal` doesn't trust that it fits.
    pub fn reconfigure(&mut self, size: winit::dpi::PhysicalSize<u32>) {
        self.set_surface_size(size, true);
    }

    fn set_surface_size(&mut self, size: winit::dpi::PhysicalSize<u32>, force: bool) {
        let current = (self.config.width, self.config.height);
        if let Some((width, height)) = surface_configure(current, size, force) {
            self.config.width = width;
            self.config.height = height;
            self.surface_dirty = true;
        }
    }

    /// The size the surface is (or is about to be) configured for — what
    /// every frame is drawn at, whatever size the window really is.
    pub fn surface_size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Whether a frame since the last call was presented to a swapchain
    /// that no longer fits the window. Clears the flag.
    pub fn take_suboptimal(&mut self) -> bool {
        std::mem::take(&mut self.surface_suboptimal)
    }

    pub fn cell_width(&self) -> f32 {
        self.cell_width
    }

    pub fn line_height(&self) -> f32 {
        self.line_height
    }

    /// Swap in a new theme (used by config hot-reload). Caller must
    /// `request_redraw` after — this only updates the cached colors
    /// the next frame will read.
    pub fn set_theme(&mut self, theme: ThemeColors) {
        self.theme = theme;
        // Cached rects and shaped spans bake in resolved colours.
        for st in self.pane_state.values_mut() {
            for r in st.rows.iter_mut() {
                r.content_hash = u64::MAX;
                r.key = u64::MAX;
            }
        }
        self.clear_chrome_text();
    }

    /// Swap in new font metrics (used by config hot-reload). Re-creates
    /// the chrome buffers at the new line height + re-estimates
    /// cell_width. Returns the new (cell_width, line_height) so the
    /// caller can recompute the daemon-side grid size and send a
    /// ResizeWindow. Caller must `request_redraw` after.
    pub fn set_font(
        &mut self,
        logical_size: f32,
        logical_line_height: f32,
        family: &str,
    ) -> (f32, f32) {
        let family = installed_family(family);
        if &*self.family != family {
            // Named ↔ generic changes which faces carry `monospaced`
            // (see `FontDb`); rebuild ours, and workers follow the bumped
            // generation. IDs are unchanged, so glyph caches stay valid.
            if family.is_empty() != self.family.is_empty() {
                self.font_system = font_db(family).font_system();
            }
            self.slant = italic_style(family);
            warm_faces(&mut self.font_system, family, self.slant);
            prewarm_font_systems(family, self.slant);
            self.family = Arc::from(family);
            // Shaped rows bake in the face.
            for st in self.pane_state.values_mut() {
                for r in st.rows.iter_mut() {
                    r.content_hash = u64::MAX;
                    r.key = u64::MAX;
                }
            }
        }
        self.logical_font_size = logical_size;
        self.logical_line_height = logical_line_height;
        self.font_size = logical_size * self.scale_factor;
        self.line_height = logical_line_height * self.scale_factor;
        self.cell_width = estimate_cell_width(
            &mut self.font_system,
            self.font_size,
            self.line_height,
            &self.family,
        );
        self.palette_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.finder_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.which_key_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.popup_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.badge_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.toast_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.sidebar_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.help_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.title_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.banner_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.cursor_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        self.preview_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_size, self.line_height),
        );
        // The buffers above are new and empty: a cache that still holds
        // the old text would skip shaping into them.
        self.clear_chrome_text();
        (self.cell_width, self.line_height)
    }

    /// Forget the composed chrome text so the next frame reshapes it
    /// (new buffers, or colours baked into the spans changed).
    fn clear_chrome_text(&mut self) {
        self.title_last.clear();
        self.banner_last.clear();
        self.which_key_last.clear();
        self.popup_last.clear();
        self.badge_last.clear();
        self.toast_last.clear();
        self.sidebar_last.clear();
        // The peek's rows and card bake in colours, face and metrics;
        // the next frame makes them again.
        self.peek_state = None;
        self.peek_card = None;
    }

    /// Hit-test against the toasts drawn last frame: a toast (go to its
    /// pane) or the hint line under them; `None` anywhere else, where the
    /// click is the panes'.
    pub fn toast_at(&self, px: f32, py: f32) -> Option<ToastHit> {
        hit_toast(&self.toast_bounds, px, py)
    }

    /// Hit-test against the tabs drawn in the strip, top or bottom.
    /// Returns the tab's key (its index) whose rectangle contains
    /// `(px, py)`. The rectangles are populated each frame the strip
    /// draws (see the tab-strip block in `render`); a hidden bar has none.
    pub fn tab_at(&self, px: f32, py: f32) -> Option<&str> {
        hit_tab(&self.tab_bounds, px, py)
    }

    pub fn cell_at(&self, px: f32, py: f32) -> (u16, u16) {
        self.chrome().cell_at(px, py)
    }

    /// The cells the key hint's row has: what `crate::hint::pages`
    /// fits to.
    pub fn hint_cols(&self) -> usize {
        let inner_w = (self.config.width as f32 - self.padding * 2.0).max(self.cell_width);
        (inner_w / self.cell_width).floor().max(1.0) as usize
    }

    /// Where the key hint goes: one row, above a bottom strip so the
    /// tabs stay visible and clickable.
    fn which_key_layout(&self) -> WkLayout {
        let panel_h = self.line_height + self.padding * 2.0;
        WkLayout {
            panel_y: self.config.height as f32 - self.chrome().bottom_reserve() - panel_h,
            panel_h,
        }
    }

    pub fn grid_size(&self) -> (u16, u16) {
        self.chrome().grid_size()
    }

    /// The grid a window of `size` would hold, or `None` when it is too
    /// small to be a terminal at all (see `MIN_GRID`).
    pub fn usable_grid(&self, size: winit::dpi::PhysicalSize<u32>) -> Option<(u16, u16)> {
        usable_grid(self.chrome().cells_in(size.width, size.height))
    }

    /// Drop the buffer for a pane that no longer exists in the layout.
    pub fn drop_pane(&mut self, id: PaneId) {
        self.pane_state.remove(&id);
        self.image_textures.retain(|(p, _), _| *p != id);
    }

    /// Let go of what has not been used for `age::UNUSED_FOR`: the row
    /// buffers of panes not drawn (tabs not shown), picture textures not
    /// drawn, the font picks no row asked for; and, once a day, the font
    /// systems and the glyph atlas, rebuilt with only what the screen
    /// shows. That rebuild waits for a pause in typing (`idle`): it
    /// costs 2.5–4 ms here and 1–2 ms in the next frame (measured,
    /// `fallback_pictures::rebuild_timing`), the workers' 10–25 ms on a
    /// thread of its own. Nothing on screen changes or reshapes.
    pub fn sweep(&mut self, now: Instant, idle: bool) -> Swept {
        retain_used(&mut self.pane_state, now, |s| s.drawn);
        retain_used(&mut self.image_textures, now, |(_, at)| *at);
        fallback::sweep(now);
        // Scratch vectors keep the capacity of their busiest frame.
        self.rects = Vec::new();
        self.overlay_rects = Vec::new();
        self.tab_bounds = Vec::new();
        self.toast_bounds = Vec::new();
        self.bar_buffers = Vec::new();
        if !crate::age::stale(self.text_built, now) {
            return Swept::Done;
        }
        if !idle {
            return Swept::Waiting;
        }
        self.text_built = now;
        self.font_system = font_db(&self.family).font_system();
        warm_faces(&mut self.font_system, &self.family, self.slant);
        renew_font_systems_in_background(self.family.clone(), self.slant);
        self.atlas = TextAtlas::with_color_mode(
            &self.device,
            &self.queue,
            &self.glyph_cache,
            self.config.format,
            self.color_mode,
        );
        self.text_renderer = TextRenderer::new(
            &mut self.atlas,
            &self.device,
            MultisampleState::default(),
            None,
        );
        self.cursor_text = TextRenderer::new(
            &mut self.atlas,
            &self.device,
            MultisampleState::default(),
            None,
        );
        Swept::Rebuilt
    }

    /// Discard all cached per-pane row buffers. The next frame will rebuild
    /// them from scratch at the current pane dimensions. Reserved for cases
    /// where the cell width truly changes (font size, scale factor); a row
    /// count change alone is handled in `update_pane`.
    #[allow(dead_code)]
    pub fn invalidate_panes(&mut self) {
        self.pane_state.clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        panes: &[PaneRender],
        win: WindowRender,
        overlay: Option<PaletteOverlay>,
        finder: Option<FinderOverlay>,
        which_key: Option<WhichKeyOverlay>,
        help: Option<HelpOverlay>,
        peek: Option<PeekOverlay>,
        decoded_images: &HashMap<(PaneId, u32), DecodedImage>,
        window_focused: bool,
        blink_on: bool,
        bell_flash: bool,
    ) -> Result<()> {
        self.rects.clear();
        self.overlay_rects.clear();
        self.cursor_glyph = None;
        // Nothing of a closed peek is kept.
        if peek.is_none() {
            self.peek_state = None;
            self.peek_card = None;
        }
        // The finder and the help modal lay a full-screen scrim + card over
        // everything. Every text area — terminal rows included — goes into
        // one `text_renderer.render()` that runs *after* the quad pass, so
        // grid glyphs would paint straight over the card and shred the text
        // on it. Alpha can't fix that; the rows have to stay out of the
        // frame entirely while a modal owns the screen.
        let modal_covers_screen = finder.is_some() || help.is_some();
        let trace = latency_trace();
        let t0 = std::time::Instant::now();
        self.stat_rows_walked = 0;
        self.stat_rows_cached = 0;
        self.stat_rows_walked_why = 0;
        self.stat_reshape_us = 0;
        self.stat_rows_reshaped = 0;
        let mut t_panes_us = 0u64;
        let mut t_overlays_us = 0u64;

        // ---- Pre-pass: bucket decoded images by pane, sort by z so the
        // draw order below is back-to-front, and compute the cell rect
        // each image covers. `update_pane` reads the coverage map so
        // glyphs and bg rects under an image are suppressed (text would
        // otherwise overdraw the picture and the per-cell bg layer would
        // peek through anti-aliased edges).
        let cell_w = self.cell_width;
        let line_h = self.line_height;
        let mut per_pane_images: HashMap<PaneId, Vec<(u32, &DecodedImage)>> = HashMap::new();
        for ((p, id), dec) in decoded_images.iter() {
            // Hidden entries are `a=t`-style transmissions waiting for a
            // later `a=p` to surface them; skip them in both coverage
            // and draw lists.
            if dec.hidden {
                continue;
            }
            per_pane_images.entry(*p).or_default().push((*id, dec));
        }
        for v in per_pane_images.values_mut() {
            v.sort_by_key(|(_, d)| d.z_index);
        }
        let mut coverage: HashMap<PaneId, std::collections::HashSet<(u16, u16)>> = HashMap::new();
        for (pane_id, imgs) in per_pane_images.iter() {
            let set = coverage.entry(*pane_id).or_default();
            for (_, dec) in imgs {
                let (cells_w_eff, cells_h_eff) = effective_image_cells(dec, cell_w, line_h);
                for dy in 0..cells_h_eff {
                    for dx in 0..cells_w_eff {
                        set.insert((dec.place_col + dx, dec.place_row + dy));
                    }
                }
            }
        }

        // Tiled cells under a visible float draw nothing; the float paints
        // its own opaque background later in the same quad list.
        for f in panes.iter().filter(|p| p.floating) {
            for t in panes.iter().filter(|p| !p.floating) {
                let (fr, tr) = (f.cell_rect, t.cell_rect);
                let x0 = fr.x.max(tr.x);
                let x1 = (fr.x + fr.w).min(tr.x + tr.w);
                let y0 = fr.y.max(tr.y);
                let y1 = (fr.y + fr.h).min(tr.y + tr.h);
                if x0 >= x1 || y0 >= y1 {
                    continue;
                }
                let set = coverage.entry(t.id).or_default();
                for y in y0..y1 {
                    for x in x0..x1 {
                        set.insert((x - tr.x, y - tr.y));
                    }
                }
            }
        }

        // ---- Pass 1: update each pane's buffer + collect bg rects, then
        // the dividers between the tiled panes, then the floats (their
        // opaque canvas and frame go over the dividers).
        let t_panes = std::time::Instant::now();
        let slots: Vec<[f32; 4]> = panes
            .iter()
            .filter(|p| !p.floating)
            .map(|p| self.px_rect(p.slot_rect))
            .collect();
        let tiled_px = bounding(&slots);
        let win_w = self.config.width as f32;
        for floating in [false, true] {
            for pr in panes.iter().filter(|p| p.floating == floating) {
                let bleed = if floating {
                    [0.0; 2]
                } else {
                    edge_bleed(self.px_rect(pr.cell_rect), tiled_px, win_w)
                };
                self.update_pane(pr, &win, window_focused, bleed, coverage.get(&pr.id), None);
            }
            if !floating {
                self.push_dividers(panes, &slots, window_focused);
            }
        }
        // The peek goes over all of them, its quads after theirs.
        if let Some(p) = peek.as_ref() {
            self.push_peek(p, &win, window_focused);
        }
        for pr in panes {
            self.push_cursor_overlay(pr, window_focused, blink_on);
        }
        if trace {
            t_panes_us = t_panes.elapsed().as_micros() as u64;
        }
        let t_overlays = std::time::Instant::now();

        // ---- Pass 2: build pane text areas — one per ROW per pane.
        let bounds_w = self.config.width as i32;
        let bounds_h = self.config.height as i32;
        // Grid text stops where the which-key sheet starts.
        let wk_layout = which_key
            .as_ref()
            .filter(|_| overlay.is_none() && finder.is_none())
            .map(|_| self.which_key_layout());
        let clip_bottom = wk_layout
            .as_ref()
            .map(|l| l.panel_y as i32)
            .unwrap_or(bounds_h);
        let default_color = Color::rgb(self.theme.fg[0], self.theme.fg[1], self.theme.fg[2]);
        let mut text_areas: Vec<TextArea> = Vec::new();
        let chrome = self.chrome();
        let palette_h = self.line_height + self.padding * 2.0;

        // ---- What a hidden bar shows instead: a popup card (tabs,
        // staged diff, notice) bottom-centre and a sticky-mode badge
        // bottom-right. Both float just above whatever owns the bottom
        // edge — the which-key sheet, the palette, or nothing. Composed
        // only when there is something to say, so an idle hidden bar
        // costs nothing. Their rects are holes the grid's text is cut
        // around below: glyphs render after every quad, so a card alone
        // can't hide the rows under it.
        // The peek is what the user is reading: the popup, the badge,
        // the toasts and the sidebar stay away while it is up.
        let peek_rect = peek.as_ref().map(|p| self.px_rect(p.layout.panel));
        let quiet = modal_covers_screen || peek.is_some();
        let (popup, badge) = if quiet || dial_back() {
            (None, None)
        } else {
            (
                compose_popup(&win, chrome.tab_bar),
                compose_badge(&win, chrome.tab_bar),
            )
        };
        let float_bottom = match (&wk_layout, overlay.is_some()) {
            (Some(l), _) => Some(l.panel_y),
            (None, true) => Some(self.config.height as f32 - chrome.bottom_reserve() - palette_h),
            (None, false) => None,
        };
        // The tab sidebar, floating top left over the grid while a ⌘t /
        // ⌘s group is open, sized to what it holds. Like the popup, a
        // hole the grid's text is cut around, and the popup centres in
        // what it leaves of the width.
        let sidebar = win
            .sidebar
            .as_ref()
            .filter(|_| !quiet && !dial_back())
            .map(|sb| {
                let (cols, lines) = sidebar_want(sb);
                (sb, chrome.sidebar(cols, lines))
            });
        let sidebar_rect = sidebar.as_ref().map(|(_, g)| g.rect);
        let left_edge = sidebar_rect.map_or(0.0, |r| r[0] + r[2]);
        let popup_rect = popup.as_ref().map(|p| {
            let margin = self.cell_width + self.padding;
            let w = (p.cols as f32 * self.cell_width + margin * 2.0)
                .min(self.config.width as f32 - left_edge - self.padding * 2.0);
            let h = p.lines as f32 * self.line_height + self.padding * 2.0;
            let bottom = float_bottom.unwrap_or(self.config.height as f32 - self.padding * 2.0);
            [
                (left_edge + (self.config.width as f32 - left_edge - w) / 2.0).round(),
                bottom - h,
                w,
                h,
            ]
        });
        let badge_rect = badge.as_ref().map(|(text, _, _)| {
            // One cell of pill either side of the text.
            let w = (text.chars().count() + 2) as f32 * self.cell_width;
            let h = self.line_height + self.padding;
            let bottom = float_bottom.unwrap_or(self.config.height as f32 - self.padding);
            [
                self.config.width as f32 - self.padding - w,
                bottom - h,
                w,
                h,
            ]
        });
        // ---- The toasts: this window's notices, stacked top right over
        // the panes (`compose_toasts`), clear of the sidebar and above
        // the which-key sheet or the palette. Composed only while there
        // are some: none costs one empty-slice check. Another hole the
        // grid's text is cut around.
        let toast_stack = if quiet {
            None
        } else {
            let (cols, rows) = self.grid_size();
            let rows = match float_bottom {
                Some(b) => rows.min(
                    ((b - chrome.grid_top()) / self.line_height)
                        .floor()
                        .max(0.0) as u16,
                ),
                None => rows,
            };
            let min_left = sidebar_rect.map_or(0, |r| {
                ((r[0] + r[2] - self.padding) / self.cell_width)
                    .ceil()
                    .max(0.0) as u16
            });
            compose_toasts(win.toasts, cols, rows, min_left)
        };
        self.toast_bounds = match &toast_stack {
            Some(st) => toast_bounds(st, &chrome),
            None => Vec::new(),
        };
        let toast_rect = toast_stack.as_ref().map(|st| {
            [
                self.padding + st.rect.x as f32 * self.cell_width,
                chrome.grid_top() + st.rect.y as f32 * self.line_height,
                st.rect.w as f32 * self.cell_width,
                st.rect.h as f32 * self.line_height,
            ]
        });
        let mut hole_buf = [[0.0f32; 4]; 4];
        let mut n_holes = 0;
        // With the peek up the others are put away (`quiet`): it is the
        // one hole.
        let cut = match peek_rect {
            Some(r) => [Some(r), None, None, None],
            None => [sidebar_rect, popup_rect, badge_rect, toast_rect],
        };
        for r in cut.into_iter().flatten() {
            hole_buf[n_holes] = r;
            n_holes += 1;
        }
        let holes = &hole_buf[..n_holes];
        // A grid row's text bounds: the full width, or the stretches
        // either side of the holes it crosses.
        let row_bounds = |top: f32, bottom: f32| {
            if holes.is_empty() {
                ([(0, bounds_w); 5], 1)
            } else {
                row_gaps(holes, top, bottom, bounds_w)
            }
        };

        // ---- Stack title bars: a dim strip with the pane's name for each
        // collapsed member; clicking one (handled in app) brings it up.
        self.bar_buffers.clear();
        for bar in win.stack_bars {
            let mut buf = Buffer::new(
                &mut self.font_system,
                Metrics::new(self.font_size, self.line_height),
            );
            let w_px = bar.rect.w as f32 * self.cell_width;
            buf.set_size(&mut self.font_system, Some(w_px), Some(self.line_height));
            let dim = Color::rgb(
                self.theme.border_inactive[0],
                self.theme.border_inactive[1],
                self.theme.border_inactive[2],
            );
            let fg = Color::rgb(self.theme.fg[0], self.theme.fg[1], self.theme.fg[2]);
            let base = Attrs::new().family(fam(&self.family));
            let label = format!(" {}", bar.label);
            let pos = format!("  {}", bar.position);
            set_rich_pinned(
                &mut buf,
                &mut self.font_system,
                [
                    (label.as_str(), base.color(fg)),
                    (pos.as_str(), base.color(dim)),
                ],
                base,
            );
            buf.shape_until_scroll(&mut self.font_system, false);
            self.bar_buffers.push(buf);
            let x = bar.rect.x as f32 * self.cell_width + self.padding;
            let y = bar.rect.y as f32 * self.line_height + self.grid_top();
            self.rects.push(Rect {
                x,
                y,
                w: w_px,
                h: self.line_height,
                color: self.theme.finder_select_bg,
                alpha: 0.6,
            });
        }
        for (bar, buf) in win
            .stack_bars
            .iter()
            .zip(self.bar_buffers.iter())
            .filter(|_| !modal_covers_screen)
        {
            let top = bar.rect.y as f32 * self.line_height + chrome.grid_top();
            let (gaps, n) = row_bounds(top, top + self.line_height);
            for &(left, right) in &gaps[..n] {
                text_areas.push(TextArea {
                    buffer: buf,
                    left: bar.rect.x as f32 * self.cell_width + self.padding,
                    top,
                    scale: 1.0,
                    bounds: TextBounds {
                        left,
                        top: 0,
                        right,
                        bottom: clip_bottom,
                    },
                    default_color,
                    custom_glyphs: &[],
                });
            }
        }

        for pr in panes.iter().filter(|_| !modal_covers_screen) {
            let Some(state) = self.pane_state.get(&pr.id) else {
                continue;
            };
            let pane_left = pr.cell_rect.x as f32 * self.cell_width + self.padding;
            let pane_top = pr.cell_rect.y as f32 * self.line_height + chrome.grid_top();
            for (row_idx, row) in state.rows.iter().enumerate() {
                if !row.has_content {
                    continue;
                }
                let top = pane_top + row_idx as f32 * self.line_height;
                let (gaps, n) = row_bounds(top, top + self.line_height);
                for &(left, right) in &gaps[..n] {
                    text_areas.push(TextArea {
                        buffer: &row.buffer,
                        left: pane_left,
                        top,
                        scale: 1.0,
                        bounds: TextBounds {
                            left,
                            top: 0,
                            right,
                            bottom: clip_bottom,
                        },
                        default_color,
                        custom_glyphs: &[],
                    });
                }
            }
        }
        // ---- The peek's rows, inside its screen, and its card's text.
        if let (Some(p), Some([px, py, pw, ph])) = (peek.as_ref(), peek_rect) {
            let [sx, sy, sw, sh] = self.px_rect(p.layout.screen);
            if let (Some(_), Some(state)) = (&p.view, self.peek_state.as_ref()) {
                for (row_idx, row) in state.rows.iter().enumerate() {
                    if !row.has_content {
                        continue;
                    }
                    text_areas.push(TextArea {
                        buffer: &row.buffer,
                        left: sx,
                        top: sy + row_idx as f32 * self.line_height,
                        scale: 1.0,
                        bounds: TextBounds {
                            left: sx as i32,
                            top: sy as i32,
                            right: (sx + sw) as i32,
                            bottom: (sy + sh) as i32,
                        },
                        default_color,
                        custom_glyphs: &[],
                    });
                }
            }
            if let Some((buf, _)) = self.peek_card.as_ref() {
                text_areas.push(TextArea {
                    buffer: buf,
                    left: px + self.cell_width,
                    top: py,
                    scale: 1.0,
                    bounds: TextBounds {
                        left: px as i32,
                        top: py as i32,
                        right: (px + pw - self.cell_width) as i32,
                        bottom: (py + ph) as i32,
                    },
                    default_color,
                    custom_glyphs: &[],
                });
            }
        }

        // ---- Tab strip, top or bottom: the session and its tabs on the
        // left, mode / status chips and the focused pane's label after
        // them. The active tab is highlighted with the accent
        // (theme.border_active) and dark fg (theme.bg) for contrast against
        // the fill. Tab rects are stashed in `self.tab_bounds` so the
        // mouse handler can hit-test via `Renderer::tab_at`. A hidden bar
        // draws none of this; the popup below stands in for it.
        self.tab_bounds.clear();
        if let Some(strip_y) = chrome.strip_y() {
            let strip_h = chrome.strip_h();
            let at_top = chrome.tab_bar == TabBar::Top;
            let accent = self.scale_factor.max(1.0).round();
            self.rects.push(Rect {
                x: 0.0,
                y: strip_y,
                w: self.config.width as f32,
                h: strip_h,
                color: self.theme.palette_bg,
                ..Default::default()
            });
            // The hairline goes on the edge that faces the grid.
            self.rects.push(Rect {
                x: 0.0,
                y: if at_top {
                    strip_y + strip_h - accent
                } else {
                    strip_y
                },
                w: self.config.width as f32,
                h: accent,
                color: self.theme.border_inactive,
                ..Default::default()
            });

            // Chips start right of the traffic lights when they share
            // the strip, and the one-row band is centred in it.
            let x0 = self.padding + if at_top { self.chrome_left } else { 0.0 };
            let (row_h, y_off) = strip_row(strip_h, self.line_height + self.padding);

            // Just the focused pane's label. The old "pane 1 of 2" counter
            // lived here too, but the pane you're typing in is already the
            // one with the active border — the count said nothing.
            let meta_text = match panes.iter().find(|p| p.is_focused) {
                Some(p) => p
                    .name
                    .filter(|s| !s.is_empty())
                    .or_else(|| Some(p.term.title()).filter(|s| !s.is_empty()))
                    .map(|l| format!("    {l}"))
                    .unwrap_or_default(),
                None => "    detached".to_string(),
            };
            let st = compose_strip(&win, &meta_text);

            // Pills. Each label's rect extends one cell either side
            // (TAB_PAD) and is inset from the strip edges so it reads
            // as a chip rather than a column. Inactive tabs get a grey
            // mixed from fg/bg so they show on any theme; the hit-boxes
            // stay full-height so clicks near the edge still land.
            let pill_y = strip_y + y_off + if at_top { accent } else { accent * 2.0 };
            let pill_h = (row_h - accent * 3.0).max(self.line_height * 0.6);
            let pill_r = (accent * 3.0).min(pill_h * 0.5);
            let pad_px = TAB_PAD as f32 * self.cell_width;
            let inactive_bg = mix(self.theme.palette_fg, self.theme.palette_bg, 0.18);
            if let Some(range) = &st.session {
                let (col, len) = st.cols(range);
                let x = x0 + (col as f32) * self.cell_width - pad_px;
                let w = (len as f32) * self.cell_width + pad_px * 2.0;
                push_pill(
                    &mut self.rects,
                    x,
                    pill_y,
                    w,
                    pill_h,
                    pill_r,
                    self.theme.ansi[2],
                );
            }
            self.tab_bounds = strip_tab_bounds(&st, &chrome, x0, accent);
            for ((_, is_active, _), (_, [rect_x, _, rect_w, _])) in
                st.tabs.iter().zip(self.tab_bounds.iter())
            {
                let color = if *is_active {
                    self.theme.border_active
                } else {
                    inactive_bg
                };
                push_pill(
                    &mut self.rects,
                    *rect_x,
                    pill_y,
                    *rect_w,
                    pill_h,
                    pill_r,
                    color,
                );
            }
            for (range, accent_chip) in &st.chips {
                let (col, len) = st.cols(range);
                let x = x0 + (col as f32) * self.cell_width - pad_px;
                let w = (len as f32) * self.cell_width + pad_px * 2.0;
                let color = if *accent_chip {
                    self.theme.border_active
                } else {
                    inactive_bg
                };
                push_pill(&mut self.rects, x, pill_y, w, pill_h, pill_r, color);
            }

            // Build attrs and feed the buffer. We only rebuild the
            // buffer when the composed text changes (matches the old
            // `title_last` cache so we don't reshape every frame).
            if self.title_last != st.text {
                let base = Attrs::new().family(fam(&self.family));
                let inactive_attrs = base.color(Color::rgb(
                    self.theme.palette_fg[0],
                    self.theme.palette_fg[1],
                    self.theme.palette_fg[2],
                ));
                let active_attrs = base.color(Color::rgb(
                    self.theme.bg[0],
                    self.theme.bg[1],
                    self.theme.bg[2],
                ));
                let sep_attrs = base.color(Color::rgba(
                    self.theme.palette_fg[0],
                    self.theme.palette_fg[1],
                    self.theme.palette_fg[2],
                    0x80,
                ));
                let meta_attrs = base.color(Color::rgba(
                    self.theme.palette_fg[0],
                    self.theme.palette_fg[1],
                    self.theme.palette_fg[2],
                    0xc0,
                ));
                let notice_attrs = base.color(Color::rgb(
                    self.theme.palette_error_fg[0],
                    self.theme.palette_error_fg[1],
                    self.theme.palette_error_fg[2],
                ));
                self.title_buffer.set_size(
                    &mut self.font_system,
                    Some(self.config.width as f32 - x0 - self.padding),
                    Some(self.line_height),
                );
                let mark_attrs = |c: [u8; 3]| {
                    base.color(Color::rgb(c[0], c[1], c[2]))
                        .weight(Weight::BOLD)
                };
                let spans_iter = st.spans.iter().map(|(r, kind)| {
                    let attrs = match kind {
                        0 => inactive_attrs,
                        1 => active_attrs,
                        2 => sep_attrs,
                        4 => notice_attrs,
                        5..=7 => mark_attrs(mark_rgb(&self.theme, *kind - 5)),
                        _ => meta_attrs,
                    };
                    (&st.text[r.clone()], attrs)
                });
                set_rich_pinned(
                    &mut self.title_buffer,
                    &mut self.font_system,
                    spans_iter,
                    base,
                );
                self.title_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                self.title_last = st.text;
            }

            text_areas.push(TextArea {
                buffer: &self.title_buffer,
                left: x0,
                top: strip_y + y_off + self.padding * 0.5,
                scale: 1.0,
                bounds: TextBounds {
                    left: 0,
                    top: 0,
                    right: bounds_w,
                    bottom: bounds_h,
                },
                default_color: Color::rgb(
                    self.theme.palette_fg[0],
                    self.theme.palette_fg[1],
                    self.theme.palette_fg[2],
                ),
                custom_glyphs: &[],
            });
        }

        // ---- The locked-sessions banner: a full-width band right under
        // the top band, tinted with the error colour and underlined in it,
        // so it can't be read as part of a pane. It has a row of its own
        // (`Chrome::top_reserve`), so it covers nothing and nothing covers
        // it; one line, clipped at the window's edge on a narrow window,
        // so what matters goes first.
        if let (Some([bx, by, bw, bh]), Some(text)) = (chrome.banner_rect(), self.banner.as_ref()) {
            let hairline = self.scale_factor.max(1.0).round();
            self.rects.push(Rect {
                x: bx,
                y: by,
                w: bw,
                h: bh,
                color: mix(self.theme.palette_error_fg, self.theme.palette_bg, 0.28),
                ..Default::default()
            });
            self.rects.push(Rect {
                x: bx,
                y: by + bh - hairline,
                w: bw,
                h: hairline,
                color: self.theme.palette_error_fg,
                ..Default::default()
            });
            let left = self.padding + self.cell_width;
            if &self.banner_last != text {
                let base = Attrs::new().family(fam(&self.family));
                let fg = Color::rgb(
                    self.theme.palette_fg[0],
                    self.theme.palette_fg[1],
                    self.theme.palette_fg[2],
                );
                // Unbounded: one line that never wraps, whatever width the
                // window has now or later; the text area clips it.
                self.banner_buffer
                    .set_size(&mut self.font_system, None, Some(self.line_height));
                set_rich_pinned(
                    &mut self.banner_buffer,
                    &mut self.font_system,
                    [(text.as_str(), base.color(fg))],
                    base,
                );
                self.banner_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                self.banner_last = text.clone();
            }
            text_areas.push(TextArea {
                buffer: &self.banner_buffer,
                left,
                top: by + (bh - self.line_height) * 0.5,
                scale: 1.0,
                bounds: TextBounds {
                    left: 0,
                    top: by as i32,
                    right: bounds_w,
                    bottom: (by + bh) as i32,
                },
                default_color,
                custom_glyphs: &[],
            });
        }

        // ---- Palette overlay (bottom strip), above a bottom tab strip so
        // its tabs stay where the mouse expects them.
        let strip_h = palette_h;
        let strip_y = self.config.height as f32 - chrome.bottom_reserve() - strip_h;
        if let Some(ov) = overlay.as_ref() {
            // Background strip + 1-pixel top accent line. Uses bg_opacity
            // so the palette bar shows the same wallpaper bleed as the
            // main canvas.
            self.rects.push(Rect {
                x: 0.0,
                y: strip_y,
                w: self.config.width as f32,
                h: strip_h,
                color: self.theme.palette_bg,
                alpha: self.theme.bg_opacity,
            });
            let accent_thickness = self.scale_factor.max(1.0).round();
            self.rects.push(Rect {
                x: 0.0,
                y: strip_y,
                w: self.config.width as f32,
                h: accent_thickness,
                color: self.theme.border_active,
                ..Default::default()
            });

            // Update palette buffer text.
            let mut prompt = String::with_capacity(2 + ov.text.len());
            prompt.push(':');
            prompt.push(' ');
            prompt.push_str(ov.text);
            let attrs_color = if ov.error.is_some() {
                self.theme.palette_error_fg
            } else {
                self.theme.palette_fg
            };
            let attrs = Attrs::new().family(fam(&self.family)).color(Color::rgb(
                attrs_color[0],
                attrs_color[1],
                attrs_color[2],
            ));
            self.palette_buffer.set_size(
                &mut self.font_system,
                Some(self.config.width as f32 - self.padding * 2.0),
                Some(self.line_height),
            );
            self.palette_buffer
                .set_text(&mut self.font_system, &prompt, attrs, Shaping::Basic);
            self.palette_buffer
                .shape_until_scroll(&mut self.font_system, false);

            // Cursor bar within the palette text, from the shaped glyphs
            // (a wide glyph typed into the line would shift everything
            // after it off the cell grid). Prompt is ": " — 2 bytes.
            let cursor_byte = 2 + ov
                .text
                .char_indices()
                .nth(ov.cursor_col)
                .map(|(i, _)| i)
                .unwrap_or(ov.text.len());
            let cursor_x = caret_x(&self.palette_buffer, 0, cursor_byte)
                .map(|x| self.padding + x)
                .unwrap_or(self.padding + (2 + ov.cursor_col) as f32 * self.cell_width);
            let cursor_w = self.scale_factor.max(1.0).round() * 2.0;
            if blink_on && window_focused {
                self.rects.push(Rect {
                    x: cursor_x,
                    y: strip_y + self.padding,
                    w: cursor_w,
                    h: self.line_height,
                    color: self.theme.cursor,
                    ..Default::default()
                });
            }

            text_areas.push(TextArea {
                buffer: &self.palette_buffer,
                left: self.padding,
                top: strip_y + self.padding,
                scale: 1.0,
                bounds: TextBounds {
                    left: 0,
                    top: 0,
                    right: bounds_w,
                    bottom: bounds_h,
                },
                default_color: Color::rgb(
                    self.theme.palette_fg[0],
                    self.theme.palette_fg[1],
                    self.theme.palette_fg[2],
                ),
                custom_glyphs: &[],
            });
        }

        // ---- Finder overlay: centered popup card (matches the help overlay).
        if let Some(fv) = finder.as_ref() {
            // Sum the line counts of each item — sessions kind can have
            // multi-line items (expanded pane drilldown).
            let lines_per_item: Vec<usize> = fv
                .visible
                .iter()
                .map(|s| s.lines().count().max(1))
                .collect();
            let result_rows: usize = lines_per_item.iter().sum::<usize>().max(1);
            let footer_rows = if fv.footer.is_some() { 2.0 } else { 0.0 };
            let location_rows = if fv.location.is_some() { 1.0 } else { 0.0 };
            // location? + input + spacer + results + spacer + footer
            let preview_lines = fv.preview.map(|p| p.lines().count().min(24)).unwrap_or(0);
            let content_rows = (location_rows + result_rows as f32 + 3.0 + footer_rows)
                .max(preview_lines as f32 + 3.0);
            let card_h = content_rows * self.line_height + self.padding * 4.0;
            let card_w = if fv.preview.is_some() {
                (self.config.width as f32 * 0.9).min(self.cell_width * 170.0)
            } else {
                (self.config.width as f32 * 0.7).min(self.cell_width * 90.0)
            };
            // With a preview, the list takes the left half.
            let list_w = if fv.preview.is_some() {
                (card_w * 0.5).round()
            } else {
                card_w
            };
            let card_x = (self.config.width as f32 - card_w) / 2.0;
            let card_y = (self.config.height as f32 - card_h) / 2.0;
            let inner_left = card_x + self.padding * 2.0;
            let inner_top = card_y + self.padding * 2.0;
            let accent = self.scale_factor.max(1.0).round();

            // Scrim under the card. Uses the same alpha as the main surface
            // so the popup respects the user's transparency setting — the
            // wallpaper bleeds through the popup the same way it does
            // through ply's canvas.
            self.rects.push(Rect {
                x: 0.0,
                y: 0.0,
                w: self.config.width as f32,
                h: self.config.height as f32,
                color: self.theme.palette_bg,
                alpha: self.theme.bg_opacity,
            });
            // Card body + top accent. Opaque on purpose: the scrim above
            // still honours `bg_opacity` so the desktop shows through
            // around the card, but text on the card needs a solid ground.
            self.rects.push(Rect {
                x: card_x,
                y: card_y,
                w: card_w,
                h: card_h,
                color: self.theme.finder_bg,
                alpha: 1.0,
            });
            // Border on all four sides, like the help modal.
            for (x, y, w, hh) in [
                (card_x, card_y, card_w, accent),
                (card_x, card_y + card_h - accent, card_w, accent),
                (card_x, card_y, accent, card_h),
                (card_x + card_w - accent, card_y, accent, card_h),
            ] {
                self.rects.push(Rect {
                    x,
                    y,
                    w,
                    h: hh,
                    color: self.theme.border_active,
                    ..Default::default()
                });
            }

            // Highlight bar behind the selected result row. With expanded
            // sessions, items above the selected one may span multiple lines —
            // sum their heights so the bar lands on the right line. Location
            // line (when present) pushes everything down by 1 row.
            let location_lines = if fv.location.is_some() { 1 } else { 0 };
            let header_rows = location_lines + 2; // location? + input + spacer
            // Input field: a darker bar with an accent stripe, same as the
            // help modal's search row.
            let input_y = inner_top + location_lines as f32 * self.line_height;
            self.rects.push(Rect {
                x: card_x + self.padding,
                y: input_y,
                w: list_w - self.padding * 2.0,
                h: self.line_height,
                color: self.theme.bg,
                ..Default::default()
            });
            self.rects.push(Rect {
                x: card_x + self.padding,
                y: input_y,
                w: accent * 2.0,
                h: self.line_height,
                color: self.theme.border_active,
                ..Default::default()
            });
            if !fv.visible.is_empty() && fv.selected_visible < fv.visible.len() {
                let preceding_lines: usize = lines_per_item.iter().take(fv.selected_visible).sum();
                let row_y = inner_top + (preceding_lines + header_rows) as f32 * self.line_height;
                self.rects.push(Rect {
                    x: card_x,
                    y: row_y,
                    w: list_w,
                    h: self.line_height,
                    color: self.theme.finder_select_bg,
                    ..Default::default()
                });
            }

            // Build the finder content as styled spans. Style tags:
            //   0 = default fg, 1 = dim (border_inactive), 2 = accent flame
            //   3 = number (amber), 4 = match (bright red), 5 = prompt (ember)
            let mut content = String::new();
            let mut ranges: Vec<(std::ops::Range<usize>, u8)> = Vec::new();
            let location_lines: usize = if let Some(loc) = fv.location {
                push_span("in ", 1, &mut content, &mut ranges);
                push_span(loc, 2, &mut content, &mut ranges);
                push_span("\n", 1, &mut content, &mut ranges);
                1
            } else {
                0
            };
            let prompt_prefix = match fv.rename_kind {
                Some(kind) => format!("rename {kind} → "),
                None => format!(":{} ", fv.kind_label),
            };
            push_span(&prompt_prefix, 5, &mut content, &mut ranges);
            // The cursor's byte offset within the input line, for placing
            // the bar once the line is shaped.
            let cursor_byte = prompt_prefix.len()
                + fv.input
                    .char_indices()
                    .nth(fv.cursor_col)
                    .map(|(i, _)| i)
                    .unwrap_or(fv.input.len());
            push_span(fv.input, 0, &mut content, &mut ranges);
            if fv.rename_kind.is_none() {
                let count_str = format!("   [{}/{}]", fv.total_matches, fv.total_items);
                push_span(&count_str, 1, &mut content, &mut ranges);
            }
            push_span("\n\n", 1, &mut content, &mut ranges);
            if let Some(kind) = fv.rename_kind {
                push_span(
                    &format!("  (edit the {kind} name, then Enter)"),
                    1,
                    &mut content,
                    &mut ranges,
                );
            } else if fv.visible.is_empty() && fv.pending {
                push_span("  ", 1, &mut content, &mut ranges);
                push_span("scanning…", 3, &mut content, &mut ranges);
            } else if fv.visible.is_empty() {
                push_span(
                    "  (no matches — Enter to create with this name)",
                    1,
                    &mut content,
                    &mut ranges,
                );
            } else {
                for (i, line) in fv.visible.iter().enumerate() {
                    if i > 0 {
                        push_span("\n", 0, &mut content, &mut ranges);
                    }
                    let selected = i == fv.selected_visible;
                    let mark = if selected { "▶ " } else { "  " };
                    let line_start = ranges.len();
                    push_span(
                        mark,
                        if selected { 2 } else { 1 },
                        &mut content,
                        &mut ranges,
                    );
                    match fv.kind {
                        FinderKindHint::Files | FinderKindHint::Dirs => {
                            style_file_line(line, &mut content, &mut ranges)
                        }
                        FinderKindHint::History => {
                            style_history_line(line, &mut content, &mut ranges)
                        }
                        FinderKindHint::Ripgrep => style_rg_line(line, &mut content, &mut ranges),
                        FinderKindHint::MovePane => {
                            style_session_line(line, &mut content, &mut ranges)
                        }
                        FinderKindHint::Rename | FinderKindHint::Themes | FinderKindHint::Fonts => {
                            push_span(line, 0, &mut content, &mut ranges)
                        }
                    }
                    // The highlighted row sits on the accent bar: dark bold
                    // text there, whatever colours the line was given.
                    if selected {
                        for (_, kind) in ranges[line_start..].iter_mut() {
                            *kind = 6;
                        }
                    }
                }
            }
            if let Some(f) = fv.footer {
                push_span("\n\n  ", 1, &mut content, &mut ranges);
                push_span(f, 1, &mut content, &mut ranges);
            }

            let base = Attrs::new().family(fam(&self.family));
            let default_attrs = base.color(Color::rgb(
                self.theme.finder_fg[0],
                self.theme.finder_fg[1],
                self.theme.finder_fg[2],
            ));
            // Dim = 70% of the way to fg, mixed against the CARD's ground
            // (finder_bg), not the window bg — the old 50/50-against-bg
            // rule made secondary text on the card wash out.
            let dim_attrs = base.color(Color::rgb(
                dim_on_card(self.theme.palette_fg[0], self.theme.finder_bg[0]),
                dim_on_card(self.theme.palette_fg[1], self.theme.finder_bg[1]),
                dim_on_card(self.theme.palette_fg[2], self.theme.finder_bg[2]),
            ));
            let accent_attrs = base.color(Color::rgb(
                self.theme.border_active[0],
                self.theme.border_active[1],
                self.theme.border_active[2],
            ));
            let num_attrs = base.color(Color::rgb(
                self.theme.ansi[3][0],
                self.theme.ansi[3][1],
                self.theme.ansi[3][2],
            ));
            let match_attrs = base.color(Color::rgb(
                self.theme.ansi[1][0],
                self.theme.ansi[1][1],
                self.theme.ansi[1][2],
            ));
            // Prompt in the accent (not the cursor colour — on themes where
            // the two differ the popups looked like two different apps).
            let prompt_attrs = base
                .color(Color::rgb(
                    self.theme.border_active[0],
                    self.theme.border_active[1],
                    self.theme.border_active[2],
                ))
                .weight(Weight::BOLD);
            self.finder_buffer.set_size(
                &mut self.font_system,
                Some(list_w - self.padding * 4.0),
                Some(card_h - self.padding * 4.0),
            );
            let on_select_attrs = base
                .color(Color::rgb(
                    self.theme.bg[0],
                    self.theme.bg[1],
                    self.theme.bg[2],
                ))
                .weight(Weight::BOLD);
            let spans_iter = ranges.iter().map(|(r, kind)| {
                let attrs = match kind {
                    0 => default_attrs,
                    1 => dim_attrs,
                    2 => accent_attrs,
                    3 => num_attrs,
                    4 => match_attrs,
                    6 => on_select_attrs,
                    _ => prompt_attrs,
                };
                (&content[r.clone()], attrs)
            });
            set_rich_pinned(
                &mut self.finder_buffer,
                &mut self.font_system,
                spans_iter,
                base,
            );
            self.finder_buffer
                .shape_until_scroll(&mut self.font_system, false);

            // Cursor bar in the input line — shifted down when a location
            // line is shown. Placed from the shaped glyphs, not a cell
            // count: the prompt's `→` is a cell and a half wide in some
            // monospace fonts (Iosevka), which pushed the typed name half
            // a cell right of where the grid math put the bar, so the
            // bar sat on the last letter and the name looked uneditable.
            let fallback_x = inner_left
                + (prompt_prefix.chars().count() + fv.cursor_col) as f32 * self.cell_width;
            let cursor_x = caret_x(&self.finder_buffer, location_lines, cursor_byte)
                .map(|x| inner_left + x)
                .unwrap_or(fallback_x);
            let cursor_y = inner_top + location_lines as f32 * self.line_height;
            let cursor_w = accent * 2.0;
            if blink_on && window_focused {
                self.rects.push(Rect {
                    x: cursor_x,
                    y: cursor_y,
                    w: cursor_w,
                    h: self.line_height,
                    color: self.theme.cursor,
                    ..Default::default()
                });
            }

            text_areas.push(TextArea {
                buffer: &self.finder_buffer,
                left: inner_left,
                top: inner_top,
                scale: 1.0,
                bounds: TextBounds {
                    left: card_x as i32,
                    top: card_y as i32,
                    right: (card_x + list_w) as i32,
                    bottom: (card_y + card_h) as i32,
                },
                default_color: Color::rgb(
                    self.theme.finder_fg[0],
                    self.theme.finder_fg[1],
                    self.theme.finder_fg[2],
                ),
                custom_glyphs: &[],
            });

            if let Some(preview) = fv.preview {
                let split_x = card_x + list_w;
                self.rects.push(Rect {
                    x: split_x,
                    y: card_y + accent,
                    w: accent,
                    h: card_h - accent,
                    color: self.theme.border_inactive,
                    ..Default::default()
                });
                let preview_left = split_x + self.padding * 2.0;
                self.preview_buffer.set_size(
                    &mut self.font_system,
                    Some(card_w - list_w - self.padding * 4.0),
                    Some(card_h - self.padding * 4.0),
                );
                self.preview_buffer.set_text(
                    &mut self.font_system,
                    preview,
                    default_attrs,
                    Shaping::Basic,
                );
                self.preview_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                text_areas.push(TextArea {
                    buffer: &self.preview_buffer,
                    left: preview_left,
                    top: inner_top,
                    scale: 1.0,
                    bounds: TextBounds {
                        left: split_x as i32,
                        top: card_y as i32,
                        right: (card_x + card_w) as i32,
                        bottom: (card_y + card_h) as i32,
                    },
                    default_color: Color::rgb(
                        self.theme.finder_fg[0],
                        self.theme.finder_fg[1],
                        self.theme.finder_fg[2],
                    ),
                    custom_glyphs: &[],
                });
            }
        }

        // ---- Key hint: one row, the level's title, its keys (or its
        // topics), and on the right how to page and where the full list
        // is. `crate::hint` fitted it to `hint_cols`. The grid text under
        // it was clipped in pass 2, so it can be as translucent as the
        // palette without glyphs bleeding through.
        if let (Some(wk), Some(l)) = (which_key.as_ref(), wk_layout.as_ref()) {
            self.rects.push(Rect {
                x: 0.0,
                y: l.panel_y,
                w: self.config.width as f32,
                h: l.panel_h,
                color: self.theme.palette_bg,
                alpha: self.theme.bg_opacity,
            });
            let accent = self.scale_factor.max(1.0).round();
            self.rects.push(Rect {
                x: 0.0,
                y: l.panel_y,
                w: self.config.width as f32,
                h: accent,
                color: self.theme.border_active,
                ..Default::default()
            });

            // Styles: 0 key (accent bold), 2 word, 3 dim, 4 title (accent
            // bold), 5 prefix word, 6 topic name. No newline: one row.
            use crate::hint::Style as S;
            let mut text = String::new();
            let mut ranges: Vec<(std::ops::Range<usize>, u8)> = Vec::new();
            for (s, style) in wk.segs {
                let start = text.len();
                text.push_str(s);
                let k = match style {
                    S::Key => 0,
                    S::Word => 2,
                    S::Dim => 3,
                    S::Title => 4,
                    S::Prefix => 5,
                    S::Topic => 6,
                };
                ranges.push((start..text.len(), k));
            }

            let key_color = Color::rgb(
                self.theme.border_active[0],
                self.theme.border_active[1],
                self.theme.border_active[2],
            );
            let desc_color = Color::rgb(
                self.theme.palette_fg[0],
                self.theme.palette_fg[1],
                self.theme.palette_fg[2],
            );
            let dim_color = Color::rgba(
                self.theme.palette_fg[0],
                self.theme.palette_fg[1],
                self.theme.palette_fg[2],
                0x80,
            );
            let prefix_color = Color::rgb(
                self.theme.ansi[13][0],
                self.theme.ansi[13][1],
                self.theme.ansi[13][2],
            );
            let base = Attrs::new().family(fam(&self.family));

            // Reshape only when the row or the width changes: with the
            // hint up the frame is otherwise an idle blink.
            let mut sheet_key = format!("{}\u{0}{}\u{0}", self.config.width, text);
            sheet_key.extend(ranges.iter().map(|(_, k)| char::from(b'0' + k)));
            if self.which_key_last != sheet_key {
                self.which_key_buffer.set_size(
                    &mut self.font_system,
                    Some(self.config.width as f32 - self.padding * 2.0),
                    Some(l.panel_h),
                );
                self.which_key_buffer
                    .set_wrap(&mut self.font_system, glyphon::cosmic_text::Wrap::None);
                let spans_iter = ranges.iter().map(|(r, kind)| {
                    let attrs = match kind {
                        0 => base.color(key_color).weight(Weight::BOLD),
                        2 => base.color(desc_color),
                        4 => base.color(key_color).weight(Weight::BOLD),
                        5 => base.color(prefix_color).weight(Weight::BOLD),
                        6 => base.color(desc_color).weight(Weight::BOLD),
                        _ => base.color(dim_color),
                    };
                    (&text[r.clone()], attrs)
                });
                set_rich_pinned(
                    &mut self.which_key_buffer,
                    &mut self.font_system,
                    spans_iter,
                    base,
                );
                self.which_key_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                self.which_key_last = sheet_key;
            }

            text_areas.push(TextArea {
                buffer: &self.which_key_buffer,
                left: self.padding,
                top: l.panel_y + self.padding,
                scale: 1.0,
                bounds: TextBounds {
                    left: 0,
                    top: l.panel_y as i32,
                    right: bounds_w,
                    bottom: bounds_h,
                },
                default_color: desc_color,
                custom_glyphs: &[],
            });
        }

        let mut panel_bg_cut: Option<SidebarGeom> = None;
        // ---- The tab sidebar: a floating panel of the terminal's own
        // glass (its background, as see-through as the window; the
        // window's background is left out from under it below), rounded,
        // with a hairline edge. The highlighted row is a quiet tint with
        // an accent bar at its left; the current tab is accent text.
        if let Some((sb, g)) = sidebar.as_ref() {
            let [x, y, w, h] = g.rect;
            let hair = self.scale_factor.max(1.0).round();
            self.rects.extend(sidebar_panel(g, hair, &self.theme));
            panel_bg_cut = Some(*g);
            let st = compose_sidebar(sb, g.cols, g.lines);
            if let Some(line) = st.select_line {
                let row_y = g.text_top + line as f32 * self.line_height;
                self.rects.push(Rect {
                    x: x + hair,
                    y: row_y,
                    w: (w - hair * 2.0).max(0.0),
                    h: self.line_height,
                    color: sidebar_highlight(&self.theme),
                    ..Default::default()
                });
                self.rects.push(Rect {
                    x: x + hair,
                    y: row_y,
                    w: hair * 2.0,
                    h: self.line_height,
                    color: self.theme.border_active,
                    ..Default::default()
                });
            }
            // Reshape only when the text or the panel's size changes:
            // moving the highlight is a rect, not new text.
            let mut key = format!("{w}\u{0}{h}\u{0}{}\u{0}", st.text);
            key.extend(st.spans.iter().map(|(_, k)| char::from(b'0' + k)));
            if self.sidebar_last != key {
                let rgb = |c: [u8; 3]| Color::rgb(c[0], c[1], c[2]);
                let fg = self.theme.palette_fg;
                let base = Attrs::new().family(fam(&self.family));
                let attrs = [
                    base.color(rgb(self.theme.border_active))
                        .weight(Weight::BOLD),
                    base.color(Color::rgba(fg[0], fg[1], fg[2], 0x80)),
                    base.color(rgb(fg)),
                    base.color(rgb(self.theme.ansi[2])).weight(Weight::BOLD),
                    base.color(rgb(mark_rgb(&self.theme, 0)))
                        .weight(Weight::BOLD),
                    base.color(rgb(mark_rgb(&self.theme, 1)))
                        .weight(Weight::BOLD),
                    base.color(rgb(mark_rgb(&self.theme, 2)))
                        .weight(Weight::BOLD),
                ];
                self.sidebar_buffer.set_size(
                    &mut self.font_system,
                    Some((x + w - g.text_left).max(0.0)),
                    Some(h),
                );
                self.sidebar_buffer
                    .set_wrap(&mut self.font_system, glyphon::cosmic_text::Wrap::None);
                let spans_iter = st
                    .spans
                    .iter()
                    .map(|(r, k)| (&st.text[r.clone()], attrs[(*k as usize).min(6)]));
                set_rich_pinned(
                    &mut self.sidebar_buffer,
                    &mut self.font_system,
                    spans_iter,
                    base,
                );
                self.sidebar_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                self.sidebar_last = key;
            }
            // The caret: the search line's end, or the edit field's
            // cursor, where the shaped text puts it.
            if let Some((line, byte)) = st.caret
                && let Some(cx) = caret_x(&self.sidebar_buffer, line, byte)
            {
                self.rects.push(Rect {
                    x: g.text_left + cx,
                    y: g.text_top + line as f32 * self.line_height,
                    w: hair * 2.0,
                    h: self.line_height,
                    color: self.theme.border_active,
                    ..Default::default()
                });
            }
            text_areas.push(TextArea {
                buffer: &self.sidebar_buffer,
                left: g.text_left,
                top: g.text_top,
                scale: 1.0,
                bounds: TextBounds {
                    left: x as i32,
                    top: y as i32,
                    right: (x + w - hair) as i32,
                    bottom: (y + h) as i32,
                },
                default_color: Color::rgb(
                    self.theme.palette_fg[0],
                    self.theme.palette_fg[1],
                    self.theme.palette_fg[2],
                ),
                custom_glyphs: &[],
            });
        }

        // ---- The hidden bar's popup card, in the which-key sheet's
        // dress: its fill and accent top edge, the same font and key
        // colours. The session leads in green, tab numbers read like the
        // sheet's keys, and the active tab sits on the accent pill the
        // strip would give it. Sitting on the sheet or the palette it
        // reads as their header; on its own it floats bottom-centre.
        if let (Some(p), Some([x, y, w, h])) = (popup.as_ref(), popup_rect) {
            let accent = self.scale_factor.max(1.0).round();
            self.rects.push(Rect {
                x,
                y,
                w,
                h,
                color: self.theme.palette_bg,
                alpha: self.theme.bg_opacity,
            });
            // A hairline round the free edges; the bottom one only when
            // the card floats rather than sitting on the sheet / palette.
            let edge = self.theme.border_inactive;
            let bottom_edge = float_bottom
                .is_none()
                .then_some((x, y + h - accent, w, accent));
            for (ex, ey, ew, eh) in [
                Some((x, y, accent, h)),
                Some((x + w - accent, y, accent, h)),
                bottom_edge,
            ]
            .into_iter()
            .flatten()
            {
                self.rects.push(Rect {
                    x: ex,
                    y: ey,
                    w: ew,
                    h: eh,
                    color: edge,
                    ..Default::default()
                });
            }
            self.rects.push(Rect {
                x,
                y,
                w,
                h: accent,
                color: self.theme.border_active,
                ..Default::default()
            });
            let text_left = x + self.cell_width + self.padding;
            let text_top = y + self.padding;
            if let Some((line, col, len)) = p.active {
                push_pill(
                    &mut self.rects,
                    text_left + (col as f32 - 1.0) * self.cell_width,
                    text_top + line as f32 * self.line_height,
                    (len + 2) as f32 * self.cell_width,
                    self.line_height,
                    (accent * 3.0).min(self.line_height * 0.5),
                    self.theme.border_active,
                );
            }
            // Reshape only when the text or the card's width changes.
            let mut key = format!("{w}\u{0}{}\u{0}", p.text);
            key.extend(p.spans.iter().map(|(_, k)| char::from(b'0' + k)));
            if self.popup_last != key {
                let rgb = |c: [u8; 3]| Color::rgb(c[0], c[1], c[2]);
                let fg = self.theme.palette_fg;
                let base = Attrs::new().family(fam(&self.family));
                let attrs = [
                    base.color(rgb(self.theme.ansi[2])).weight(Weight::BOLD),
                    base.color(rgb(self.theme.border_active))
                        .weight(Weight::BOLD),
                    base.color(rgb(fg)),
                    base.color(Color::rgba(fg[0], fg[1], fg[2], 0x80)),
                    base.color(rgb(self.theme.bg)).weight(Weight::BOLD),
                    base.color(rgb(self.theme.palette_error_fg)),
                    base.color(Color::rgba(fg[0], fg[1], fg[2], 0xc0)),
                ];
                self.popup_buffer.set_size(
                    &mut self.font_system,
                    Some(w - (self.cell_width + self.padding) * 2.0),
                    Some(h),
                );
                self.popup_buffer
                    .set_wrap(&mut self.font_system, glyphon::cosmic_text::Wrap::None);
                let spans_iter = p
                    .spans
                    .iter()
                    .map(|(r, k)| (&p.text[r.clone()], attrs[(*k as usize).min(6)]));
                set_rich_pinned(
                    &mut self.popup_buffer,
                    &mut self.font_system,
                    spans_iter,
                    base,
                );
                self.popup_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                self.popup_last = key;
            }
            text_areas.push(TextArea {
                buffer: &self.popup_buffer,
                left: text_left,
                top: text_top,
                scale: 1.0,
                bounds: TextBounds {
                    left: x as i32,
                    top: y as i32,
                    right: (x + w - self.padding) as i32,
                    bottom: (y + h) as i32,
                },
                default_color: Color::rgb(
                    self.theme.palette_fg[0],
                    self.theme.palette_fg[1],
                    self.theme.palette_fg[2],
                ),
                custom_glyphs: &[],
            });
        }

        // ---- The hidden bar's badge: the sticky key mode on the accent
        // and SYNC on grey, the strip's own chips, bottom-right.
        if let (Some((text, chips, marks)), Some([x, y, _, h])) = (badge.as_ref(), badge_rect) {
            let accent = self.scale_factor.max(1.0).round();
            let text_left = x + self.cell_width;
            let pill_y = y + ((h - self.line_height) * 0.5).floor();
            let inactive_bg = mix(self.theme.palette_fg, self.theme.palette_bg, 0.18);
            // 0 on grey, 1 on the accent, 2 / 3 / 4 a ✓ / ✗ / • mark.
            let mut spans: Vec<(std::ops::Range<usize>, u8)> = Vec::with_capacity(8);
            let mut at = 0;
            for (range, on_accent) in chips {
                let col = text[..range.start].chars().count();
                let len = text[range.clone()].chars().count();
                push_pill(
                    &mut self.rects,
                    text_left + (col as f32 - 1.0) * self.cell_width,
                    pill_y,
                    (len + 2) as f32 * self.cell_width,
                    self.line_height,
                    (accent * 3.0).min(self.line_height * 0.5),
                    if *on_accent {
                        self.theme.border_active
                    } else {
                        inactive_bg
                    },
                );
                if range.start > at {
                    spans.push((at..range.start, 0));
                }
                // The marks chip: each count in its own colour.
                let mut inner = range.start;
                for (r, m) in marks
                    .iter()
                    .filter(|(r, _)| r.start >= range.start && r.end <= range.end)
                {
                    if r.start > inner {
                        spans.push((inner..r.start, 0));
                    }
                    spans.push((r.clone(), mark_kind(*m, 2)));
                    inner = r.end;
                }
                if range.end > inner {
                    spans.push((inner..range.end, u8::from(*on_accent)));
                }
                at = range.end;
            }
            let mut key = text.clone();
            key.extend(spans.iter().map(|(_, k)| char::from(b'0' + k)));
            if self.badge_last != key {
                let base = Attrs::new().family(fam(&self.family)).weight(Weight::BOLD);
                let on_accent = base.color(Color::rgb(
                    self.theme.bg[0],
                    self.theme.bg[1],
                    self.theme.bg[2],
                ));
                let on_grey = base.color(Color::rgb(
                    self.theme.palette_fg[0],
                    self.theme.palette_fg[1],
                    self.theme.palette_fg[2],
                ));
                self.badge_buffer.set_size(
                    &mut self.font_system,
                    Some((text.chars().count() + 1) as f32 * self.cell_width),
                    Some(self.line_height),
                );
                let theme = &self.theme;
                let spans_iter = spans.iter().map(|(r, k)| {
                    let attrs = match k {
                        0 => on_grey,
                        1 => on_accent,
                        _ => {
                            let c = mark_rgb(theme, k - 2);
                            base.color(Color::rgb(c[0], c[1], c[2]))
                        }
                    };
                    (&text[r.clone()], attrs)
                });
                set_rich_pinned(
                    &mut self.badge_buffer,
                    &mut self.font_system,
                    spans_iter,
                    base,
                );
                self.badge_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                self.badge_last = key;
            }
            text_areas.push(TextArea {
                buffer: &self.badge_buffer,
                left: text_left,
                top: pill_y,
                scale: 1.0,
                bounds: TextBounds {
                    left: 0,
                    top: 0,
                    right: bounds_w,
                    bottom: bounds_h,
                },
                default_color,
                custom_glyphs: &[],
            });
        }

        // ---- The toasts, read like a desktop banner (`toast_look`): a
        // solid blue card, white bold titles over the program's words,
        // each toast's tone a stripe down its left edge — the marks'
        // green ✓, red ✗ and yellow •.
        if let (Some(st), Some([x, y, w, h])) = (toast_stack.as_ref(), toast_rect) {
            let look = toast_look(
                &self.theme,
                st,
                [x, y, w, h],
                chrome.grid_top(),
                (self.cell_width, self.line_height),
                self.scale_factor,
            );
            self.rects.extend_from_slice(&look.rects);
            let mut key = format!("{w}\u{0}{}\u{0}", st.text);
            key.extend(st.spans.iter().map(|(_, k)| char::from(b'0' + k)));
            if self.toast_last != key {
                let base = Attrs::new().family(fam(&self.family));
                let attrs = look.text.map(|(c, bold)| {
                    let a = base.color(Color::rgba(c[0], c[1], c[2], c[3]));
                    if bold { a.weight(Weight::BOLD) } else { a }
                });
                self.toast_buffer.set_size(
                    &mut self.font_system,
                    Some(w - self.cell_width * 2.0 + 1.0),
                    Some(h),
                );
                self.toast_buffer
                    .set_wrap(&mut self.font_system, glyphon::cosmic_text::Wrap::None);
                let spans_iter = st
                    .spans
                    .iter()
                    .map(|(r, k)| (&st.text[r.clone()], attrs[(*k as usize).min(5)]));
                set_rich_pinned(
                    &mut self.toast_buffer,
                    &mut self.font_system,
                    spans_iter,
                    base,
                );
                self.toast_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                self.toast_last = key;
            }
            text_areas.push(TextArea {
                buffer: &self.toast_buffer,
                left: x + self.cell_width,
                top: y,
                scale: 1.0,
                bounds: TextBounds {
                    left: x as i32,
                    top: y as i32,
                    right: (x + w) as i32,
                    bottom: (y + h) as i32,
                },
                default_color,
                custom_glyphs: &[],
            });
        }

        // ---- Help overlay: fixed-size modal — bordered card, search field
        // on top, category sidebar on the left, and the selected category's
        // entries (or the fuzzy matches across every category) on the right.
        // The app does the filtering; this just lays rows out and scrolls.
        // The card reports its scroll bounds back so key/wheel input can be
        // clamped against what actually fit this frame.
        if let Some(h) = help.as_ref() {
            let searching = !h.query.is_empty();

            // ---- Geometry. Standard size: 80% of the window (capped at 110
            // columns) by ~70% of the height (capped at 26 body rows), so the
            // card looks the same whatever category is showing.
            let accent = self.scale_factor.max(1.0).round();
            let card_w = (self.config.width as f32 * 0.8).min(self.cell_width * 110.0);
            let inner_w = card_w - self.padding * 4.0;
            let inner_cols = ((inner_w / self.cell_width).floor() as usize).max(30);
            // title, search, blank, blank, footer
            const FIXED_ROWS: usize = 5;
            let want_h = self.config.height as f32 * 0.7;
            let body_rows = ((((want_h - self.padding * 4.0) / self.line_height).floor() as usize)
                .saturating_sub(FIXED_ROWS))
            .clamp(8, 26);
            let inner_rows = FIXED_ROWS + body_rows;
            let card_h = inner_rows as f32 * self.line_height + self.padding * 4.0;
            let card_x = ((self.config.width as f32 - card_w) / 2.0).round();
            let card_y = ((self.config.height as f32 - card_h) / 2.0).round();
            let inner_left = card_x + self.padding * 2.0;
            let inner_top = card_y + self.padding * 2.0;
            // The text, and where its pieces landed, from the pure
            // composer the tests read too.
            let ht = compose_help(h, inner_cols, body_rows, self.help_search_scroll);
            let side_cols = ht.side_cols;
            let body_left_col = ht.body_left_col;
            let body_cols = ht.body_cols;
            let scroll = ht.scroll;
            let sel_lines = ht.sel_lines;
            self.help_search_scroll = if searching { scroll } else { 0 };
            self.help_scroll_max = ht.max_scroll;
            self.help_page_rows = body_rows;
            self.help_hit_count = if searching { h.rows.len() } else { 0 };

            // ---- Rects: scrim, card, four-sided border, search field,
            // sidebar selection bar.
            self.rects.push(Rect {
                x: 0.0,
                y: 0.0,
                w: self.config.width as f32,
                h: self.config.height as f32,
                color: self.theme.palette_bg,
                alpha: self.theme.bg_opacity,
            });
            // Opaque card — see the finder's note above.
            self.rects.push(Rect {
                x: card_x,
                y: card_y,
                w: card_w,
                h: card_h,
                color: self.theme.finder_bg,
                alpha: 1.0,
            });
            for (x, y, w, hh) in [
                (card_x, card_y, card_w, accent),
                (card_x, card_y + card_h - accent, card_w, accent),
                (card_x, card_y, accent, card_h),
                (card_x + card_w - accent, card_y, accent, card_h),
            ] {
                self.rects.push(Rect {
                    x,
                    y,
                    w,
                    h: hh,
                    color: self.theme.border_active,
                    ..Default::default()
                });
            }
            let search_y = inner_top + self.line_height;
            self.rects.push(Rect {
                x: inner_left - self.padding,
                y: search_y,
                w: inner_w + self.padding * 2.0,
                h: self.line_height,
                color: self.theme.bg,
                ..Default::default()
            });
            self.rects.push(Rect {
                x: inner_left - self.padding,
                y: search_y,
                w: accent * 2.0,
                h: self.line_height,
                color: self.theme.border_active,
                ..Default::default()
            });
            let body_top = inner_top + 3.0 * self.line_height;
            // Bar behind the expanded hit while searching (only the
            // visible part of it).
            if searching && !h.rows.is_empty() && sel_lines.1 > sel_lines.0 {
                let first = sel_lines.0.max(scroll);
                let last = sel_lines.1.min(scroll + body_rows);
                if last > first {
                    self.rects.push(Rect {
                        x: inner_left + body_left_col as f32 * self.cell_width - self.padding,
                        y: body_top + (first - scroll) as f32 * self.line_height,
                        w: body_cols as f32 * self.cell_width + self.padding * 2.0,
                        h: (last - first) as f32 * self.line_height,
                        color: self.theme.border_inactive,
                        ..Default::default()
                    });
                }
            }
            if !searching && h.selected < h.categories.len().min(body_rows) {
                self.rects.push(Rect {
                    x: inner_left - self.padding,
                    y: body_top + h.selected as f32 * self.line_height,
                    w: side_cols as f32 * self.cell_width + self.padding,
                    h: self.line_height,
                    color: self.theme.finder_select_bg,
                    ..Default::default()
                });
            }

            // ---- Text (`compose_help`).
            let HelpText {
                text,
                spans: ranges,
                ..
            } = ht;

            let key_color = Color::rgb(
                self.theme.border_active[0],
                self.theme.border_active[1],
                self.theme.border_active[2],
            );
            let desc_color = Color::rgb(
                self.theme.palette_fg[0],
                self.theme.palette_fg[1],
                self.theme.palette_fg[2],
            );
            let dim_color = Color::rgb(
                dim_on_card(self.theme.palette_fg[0], self.theme.finder_bg[0]),
                dim_on_card(self.theme.palette_fg[1], self.theme.finder_bg[1]),
                dim_on_card(self.theme.palette_fg[2], self.theme.finder_bg[2]),
            );
            let match_color = Color::rgb(
                self.theme.ansi[1][0],
                self.theme.ansi[1][1],
                self.theme.ansi[1][2],
            );
            let on_select = Color::rgb(self.theme.bg[0], self.theme.bg[1], self.theme.bg[2]);
            let base = Attrs::new().family(fam(&self.family));
            let spans_iter = ranges.iter().map(|(r, kind)| {
                let attrs = match kind {
                    0 => base.color(key_color).weight(Weight::BOLD),
                    2 => base.color(desc_color),
                    4 => base.color(desc_color).weight(Weight::BOLD),
                    5 => base.color(match_color).weight(Weight::BOLD),
                    6 => base.color(on_select).weight(Weight::BOLD),
                    _ => base.color(dim_color),
                };
                (&text[r.clone()], attrs)
            });
            self.help_buffer.set_size(
                &mut self.font_system,
                Some(inner_w),
                Some(card_h - self.padding * 2.0),
            );
            // One logical row per line: wrapping is done by hand above so
            // the row count (and therefore the scroll maths) stays exact.
            self.help_buffer
                .set_wrap(&mut self.font_system, glyphon::cosmic_text::Wrap::None);
            set_rich_pinned(
                &mut self.help_buffer,
                &mut self.font_system,
                spans_iter,
                base,
            );
            self.help_buffer
                .shape_until_scroll(&mut self.font_system, false);

            text_areas.push(TextArea {
                buffer: &self.help_buffer,
                left: inner_left,
                top: inner_top,
                scale: 1.0,
                bounds: TextBounds {
                    left: card_x as i32,
                    top: card_y as i32,
                    right: (card_x + card_w) as i32,
                    bottom: (card_y + card_h) as i32,
                },
                default_color: desc_color,
                custom_glyphs: &[],
            });
        }

        // Bell flash: paint a thick border accent for ~120ms after a BEL,
        // on the window's edges, so it shows with a lone pane too (which
        // has no lines of its own) and along the edges dividers never
        // run.
        if bell_flash {
            let t = (self.scale_factor * 4.0).max(4.0).round();
            let win = (self.config.width as f32, self.config.height as f32);
            for [x, y, w, h] in bell_flash_border(win, t) {
                self.rects.push(Rect {
                    x,
                    y,
                    w,
                    h,
                    color: self.theme.border_active,
                    ..Default::default()
                });
            }
        }

        self.viewport.update(
            &self.queue,
            Resolution {
                width: self.config.width,
                height: self.config.height,
            },
        );

        // Under the sidebar's panel the window's background is not drawn:
        // the frame clears to nothing and the background goes round the
        // panel as the first rects, so the panel is the one layer of
        // glass there, as see-through as the terminal beside it.
        self.bg_cut = panel_bg_cut.is_some();
        if let Some(g) = panel_bg_cut {
            let win = (self.config.width as f32, self.config.height as f32);
            let around = window_bg_around(win, &g, &self.theme);
            self.rects.splice(0..0, around);
        }
        self.quads.update(
            &self.device,
            &self.queue,
            self.config.width as f32,
            self.config.height as f32,
            &self.rects,
            self.apply_srgb,
        );
        // The cursor layer renders after the text pass, so the block cursor
        // would sit on top of a modal card too.
        // The cursor must not poke through the which-key sheet either.
        if wk_layout.is_some() {
            let clip = clip_bottom as f32;
            self.overlay_rects.retain(|r| r.y + r.h <= clip);
        }
        // Nor through the hidden bar's popup and badge, or the sidebar.
        if !holes.is_empty() {
            self.overlay_rects
                .retain(|r| !holes.iter().any(|h| overlaps(*h, r.x, r.y, r.w, r.h)));
            let (cw, lh) = (self.cell_width, self.line_height);
            self.cursor_glyph = self
                .cursor_glyph
                .filter(|&(x, y)| !holes.iter().any(|h| overlaps(*h, x, y, cw, lh)));
        }
        let overlay_rects: &[Rect] = if modal_covers_screen {
            &[]
        } else {
            &self.overlay_rects
        };
        self.overlay_quads.update(
            &self.device,
            &self.queue,
            self.config.width as f32,
            self.config.height as f32,
            overlay_rects,
            self.apply_srgb,
        );

        // ---- Image pipeline: upload any new decoded images, drop entries
        // for images that vanished (re-transmits show up as the same key
        // with a fresh RGBA buffer), build a draw list for this frame.
        //
        // Sizing honours `c=` / `r=` from the protocol (display size in
        // cells); when absent we fall back to the image's native pixel
        // size. Draws are emitted in `z=` order — back-to-front across
        // the pane so transparent fragments composite correctly.
        self.image_textures
            .retain(|key, _| decoded_images.contains_key(key));
        // Upload only what this frame draws: the panes on screen, and
        // never a hidden (`a=t`) entry, which uploads on the `a=p` that
        // surfaces it. A picture on a tab not shown holds no VRAM until
        // it is, and one not drawn for a day lets its texture go.
        let drawn_at = Instant::now();
        for pr in panes.iter().filter(|_| !modal_covers_screen) {
            for (id, dec) in per_pane_images.get(&pr.id).into_iter().flatten() {
                let key = (pr.id, *id);
                match self.image_textures.get_mut(&key) {
                    Some((gpu, at)) if gpu.width == dec.width && gpu.height == dec.height => {
                        *at = drawn_at;
                    }
                    _ => {
                        let gpu = self.image_pipeline.upload(
                            &self.device,
                            &self.queue,
                            dec.width,
                            dec.height,
                            &dec.rgba,
                        );
                        self.image_textures.insert(key, (gpu, drawn_at));
                    }
                }
            }
        }
        let mut image_draws: Vec<ImageDraw<'_>> = Vec::new();
        for pr in panes.iter().filter(|_| !modal_covers_screen) {
            let pane_left = pr.cell_rect.x as f32 * self.cell_width + self.padding;
            let pane_top = pr.cell_rect.y as f32 * self.line_height + self.grid_top();
            let Some(imgs) = per_pane_images.get(&pr.id) else {
                continue;
            };
            for (id, dec) in imgs {
                let Some((gpu, _)) = self.image_textures.get(&(pr.id, *id)) else {
                    continue;
                };
                let (w_px, h_px) = effective_image_size(dec, self.cell_width, self.line_height);
                let x = pane_left + dec.place_col as f32 * self.cell_width + dec.offset_x as f32;
                let y = pane_top + dec.place_row as f32 * self.line_height + dec.offset_y as f32;
                // Pictures draw above every quad: one under the sidebar
                // would cover it, so it sits the sidebar out.
                if sidebar_rect.is_some_and(|r| overlaps(r, x, y, w_px, h_px)) {
                    continue;
                }
                // Nor over the toasts, the user's to read, or the peek.
                if [toast_rect, peek_rect]
                    .into_iter()
                    .flatten()
                    .any(|r| overlaps(r, x, y, w_px, h_px))
                {
                    continue;
                }
                image_draws.push(ImageDraw {
                    gpu,
                    x,
                    y,
                    w: w_px,
                    h: h_px,
                });
            }
        }
        if trace {
            t_overlays_us = t_overlays.elapsed().as_micros() as u64;
        }
        let t_gpu = std::time::Instant::now();
        let text_areas_len = text_areas.len();
        self.image_pipeline.prepare(
            &self.device,
            &self.queue,
            self.config.width as f32,
            self.config.height as f32,
            self.apply_srgb,
            &image_draws,
        );

        self.text_renderer
            .prepare(
                &self.device,
                &self.queue,
                &mut self.font_system,
                &mut self.atlas,
                &self.viewport,
                text_areas,
                &mut self.swash_cache,
            )
            .context("text_renderer.prepare")?;
        let cursor_area: Vec<TextArea> = match self.cursor_glyph.filter(|_| !modal_covers_screen) {
            Some((x, y)) => vec![TextArea {
                buffer: &self.cursor_buffer,
                left: x,
                top: y,
                scale: 1.0,
                bounds: TextBounds {
                    left: 0,
                    top: 0,
                    right: bounds_w,
                    bottom: clip_bottom,
                },
                default_color,
                custom_glyphs: &[],
            }],
            None => Vec::new(),
        };
        self.cursor_text
            .prepare(
                &self.device,
                &self.queue,
                &mut self.font_system,
                &mut self.atlas,
                &self.viewport,
                cursor_area,
                &mut self.swash_cache,
            )
            .context("cursor_text.prepare")?;

        if self.surface_dirty {
            self.surface.configure(&self.device, &self.config);
            self.surface_dirty = false;
        }
        let frame = match self.surface.get_current_texture() {
            Ok(f) => {
                self.surface_suboptimal |= f.suboptimal;
                f
            }
            // The swapchain is stale (display sleep, monitor change, GPU
            // reset, a resize we haven't applied). Reconfigure and skip
            // this frame; the caller asks for another. Before this, every
            // later frame failed the same way and the window went dead.
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                tracing::warn!("surface lost/outdated; reconfiguring");
                self.surface.configure(&self.device, &self.config);
                return Err(anyhow::anyhow!("surface reconfigured; frame skipped"));
            }
            Err(wgpu::SurfaceError::Timeout) => {
                return Err(anyhow::anyhow!("surface acquire timed out; frame skipped"));
            }
            Err(e) => return Err(anyhow::Error::new(e).context("acquire frame")),
        };
        let view = frame.texture.create_view(&Default::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ply-encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("ply-pass"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear({
                            // wgpu's clear color is treated as LINEAR when the
                            // surface is sRGB-encoded (it will be auto-encoded
                            // to sRGB on write). theme.bg is an 8-bit sRGB
                            // value — convert it first. With a plain Unorm
                            // surface, no conversion happens; pass values
                            // straight through. Premultiplied alpha applies
                            // when the surface is transparent.
                            // With the sidebar up the background is rects
                            // round its panel instead, over nothing.
                            let a = if self.bg_cut {
                                0.0
                            } else {
                                self.theme.bg_opacity.clamp(0.0, 1.0) as f64
                            };
                            let to_linear = |c: u8| -> f64 {
                                let s = c as f64 / 255.0;
                                if s <= 0.04045 {
                                    s / 12.92
                                } else {
                                    ((s + 0.055) / 1.055).powf(2.4)
                                }
                            };
                            let chan = |c: u8| -> f64 {
                                if self.apply_srgb {
                                    to_linear(c)
                                } else {
                                    c as f64 / 255.0
                                }
                            };
                            wgpu::Color {
                                r: chan(self.theme.bg[0]) * a,
                                g: chan(self.theme.bg[1]) * a,
                                b: chan(self.theme.bg[2]) * a,
                                a,
                            }
                        }),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            self.quads.render(&mut pass);
            // Images render between bg quads and text glyphs so glyphs
            // sit on top of pictures (caret + selection bar are drawn as
            // quads in `self.quads` so they remain below — fine for now;
            // when we cover cells under images we'll skip those cells in
            // the quad/text passes instead of layering visually).
            self.image_pipeline.render(&mut pass, &image_draws);
            self.text_renderer
                .render(&self.atlas, &self.viewport, &mut pass)
                .context("text_renderer.render")?;
            // Cursor layer: above the glyphs.
            self.overlay_quads.render(&mut pass);
            self.cursor_text
                .render(&self.atlas, &self.viewport, &mut pass)
                .context("cursor_text.render")?;
        }
        let t_submit = std::time::Instant::now();
        self.queue.submit(std::iter::once(encoder.finish()));
        frame.present();
        self.atlas.trim();
        if trace {
            tracing::info!(
                total_us = t0.elapsed().as_micros() as u64,
                panes_us = t_panes_us,
                overlays_us = t_overlays_us,
                prepare_us = (t_submit - t_gpu).as_micros() as u64,
                submit_us = t_submit.elapsed().as_micros() as u64,
                text_areas = text_areas_len,
                rects = self.rects.len(),
                rows_walked = self.stat_rows_walked,
                rows_cached = self.stat_rows_cached,
                walk_why = self.stat_rows_walked_why,
                reshape_us = self.stat_reshape_us,
                rows_reshaped = self.stat_rows_reshaped,
                shape_call_us = SHAPE_US.swap(0, std::sync::atomic::Ordering::Relaxed),
                shape_chars = SHAPE_CHARS.swap(0, std::sync::atomic::Ordering::Relaxed),
                shape_spans = SHAPE_SPANS.swap(0, std::sync::atomic::Ordering::Relaxed),
                "frame stages"
            );
        }
        Ok(())
    }

    /// The peek's panel: an opaque card with an accent frame and a title
    /// strip; the screen, with the replica's crop drawn by `update_pane`
    /// (the panes' own row path, so its text looks as it does in its
    /// tab) and a hollow cursor where the pane's is; the picker's
    /// highlight; the card's text, shaped for pass 2, and its caret.
    fn push_peek(&mut self, p: &PeekOverlay, win: &WindowRender, window_focused: bool) {
        let [x, y, w, h] = self.px_rect(p.layout.panel);
        let hair = self.scale_factor.max(1.0).round();
        let (cw, lh) = (self.cell_width, self.line_height);
        let fill = |x, y, w, h, color| Rect {
            x,
            y,
            w,
            h,
            color,
            alpha: 1.0,
        };
        let accent = self.theme.border_active;
        let screen = p.view.as_ref().map(|_| self.px_rect(p.layout.screen));
        self.rects.extend(peek_frame(
            [x, y, w, h],
            screen,
            p.card.select_line,
            &self.theme,
            hair,
            lh,
        ));
        if let (Some(v), Some([sx, sy, _, _])) = (p.view.as_ref(), screen) {
            let pr = PaneRender {
                id: v.pane,
                cell_rect: p.layout.screen,
                slot_rect: p.layout.screen,
                term: v.term,
                selection: None,
                is_focused: false,
                name: None,
                highlights: &[],
                floating: false,
                copy_cursor: None,
            };
            self.update_pane(&pr, win, window_focused, [0.0; 2], None, Some(&v.crop));
            // The pane's cursor, if the crop shows it: hollow, since
            // keys don't go there.
            let (rows, _) = v.term.size();
            let (cur_row, cur_col) = v.term.cursor();
            let abs = (v.term.abs_rows().1 + 1).saturating_sub(rows as u64) + cur_row as u64;
            let c = v.crop;
            if v.term.cursor_visible()
                && (c.top..c.top + c.rows as u64).contains(&abs)
                && (c.left..c.left + c.cols).contains(&cur_col)
            {
                let cx = sx + (cur_col - c.left) as f32 * cw;
                let cy = sy + (abs - c.top) as f32 * lh;
                let color = self.theme.cursor;
                for (ex, ey, ew, eh) in [
                    (cx, cy, cw, hair),
                    (cx, cy + lh - hair, cw, hair),
                    (cx, cy, hair, lh),
                    (cx + cw - hair, cy, hair, lh),
                ] {
                    self.rects.push(fill(ex, ey, ew, eh, color));
                }
            }
        }
        // The card's text: reshaped only when it or the panel changes.
        let card = &p.card;
        let mut key = format!("{w}\u{0}{h}\u{0}{}\u{0}", card.text);
        key.extend(card.spans.iter().map(|(_, k)| char::from(b'0' + k)));
        if self.peek_card.as_ref().is_none_or(|(_, k)| *k != key) {
            let mut buf = match self.peek_card.take() {
                Some((b, _)) => b,
                None => Buffer::new(
                    &mut self.font_system,
                    Metrics::new(self.font_size, self.line_height),
                ),
            };
            let base = Attrs::new().family(fam(&self.family));
            let attrs = peek_attrs(&self.theme, base);
            buf.set_size(
                &mut self.font_system,
                Some((w - cw * 2.0 + 1.0).max(0.0)),
                Some(h),
            );
            buf.set_wrap(&mut self.font_system, glyphon::cosmic_text::Wrap::None);
            let spans = card
                .spans
                .iter()
                .map(|(r, k)| (&card.text[r.clone()], attrs[(*k as usize).min(7)]));
            set_rich_pinned(&mut buf, &mut self.font_system, spans, base);
            buf.shape_until_scroll(&mut self.font_system, false);
            self.peek_card = Some((buf, key));
        }
        if let (Some((line, byte)), Some((buf, _))) = (card.caret, self.peek_card.as_ref()) {
            let cx = caret_x(buf, line, byte).unwrap_or(0.0);
            self.rects.push(fill(
                x + cw + cx,
                y + line as f32 * lh,
                hair * 2.0,
                lh,
                accent,
            ));
        }
    }

    /// Cursor and copy-mode cursor for one pane, drawn above the text.
    /// Block cursors are reverse video: a block in the cell's fg with the
    /// glyph re-rendered in the cell's bg on top.
    fn push_cursor_overlay(&mut self, pr: &PaneRender, window_focused: bool, blink_on: bool) {
        if !pr.is_focused {
            return;
        }
        let pane_left = pr.cell_rect.x as f32 * self.cell_width + self.padding;
        let pane_top = pr.cell_rect.y as f32 * self.line_height + self.grid_top();
        let lh = self.line_height;
        let t1 = self.scale_factor.max(1.0).round();
        let t2 = (self.scale_factor * 2.0).max(2.0).round();
        fn outline(rects: &mut Vec<Rect>, x: f32, y: f32, w: f32, h: f32, t: f32, color: [u8; 3]) {
            let r = |x, y, w, h| Rect {
                x,
                y,
                w,
                h,
                color,
                ..Default::default()
            };
            rects.push(r(x, y, w, t));
            rects.push(r(x, y + h - t, w, t));
            rects.push(r(x, y, t, h));
            rects.push(r(x + w - t, y, t, h));
        }
        let span = |cell: Option<&ply_term::Cell>| -> f32 {
            if cell.is_some_and(|c| c.is_wide()) {
                2.0
            } else {
                1.0
            }
        };

        if let Some((cc, cr)) = pr.copy_cursor
            && !dial_back()
        {
            let x = pane_left + cc as f32 * self.cell_width;
            let y = pane_top + cr as f32 * lh;
            let w = self.cell_width * span(pr.term.cell(cr, cc));
            outline(
                &mut self.overlay_rects,
                x,
                y,
                w,
                lh,
                t2,
                self.theme.border_active,
            );
        }

        if !pr.term.cursor_visible() {
            return;
        }
        let (cur_row, cur_col) = pr.term.cursor();
        let style = pr.term.cursor_style();
        let cell = pr.term.cell(cur_row, cur_col);
        let x = pane_left + cur_col as f32 * self.cell_width;
        let y = pane_top + cur_row as f32 * lh;
        let w = self.cell_width * span(cell);
        if !window_focused {
            outline(&mut self.overlay_rects, x, y, w, lh, t1, self.theme.cursor);
            return;
        }
        if style.blink && !blink_on {
            return;
        }
        let rect = |x, y, w, h, color| Rect {
            x,
            y,
            w,
            h,
            color,
            ..Default::default()
        };
        match style.shape {
            ply_term::CursorShape::Bar => {
                self.overlay_rects
                    .push(rect(x, y, t2, lh, self.theme.cursor));
            }
            ply_term::CursorShape::Underline => {
                self.overlay_rects
                    .push(rect(x, y + lh - t2, w, t2, self.theme.cursor));
            }
            ply_term::CursorShape::Block => {
                let (fg, bg) = cell
                    .map(|c| palette::resolve_fg_bg(c, &self.theme))
                    .unwrap_or((self.theme.fg, self.theme.bg));
                self.overlay_rects.push(rect(x, y, w, lh, fg));
                if let Some(c) = cell {
                    let raw = c.contents();
                    if !raw.is_empty() && raw != " " && !c.hidden() {
                        self.cursor_buffer
                            .set_size(&mut self.font_system, Some(w * 2.0), Some(lh));
                        let mut attrs = Attrs::new()
                            .family(fam(&self.family))
                            .color(Color::rgb(bg[0], bg[1], bg[2]));
                        if c.bold() {
                            attrs = attrs.weight(Weight::BOLD);
                        }
                        if c.italic() {
                            attrs = attrs.style(self.slant);
                        }
                        set_rich_pinned(
                            &mut self.cursor_buffer,
                            &mut self.font_system,
                            [(raw, attrs)],
                            attrs,
                        );
                        self.cursor_buffer
                            .shape_until_scroll(&mut self.font_system, false);
                        self.cursor_glyph = Some((x, y));
                    }
                }
            }
        }
    }

    /// A cell rect in window px.
    fn px_rect(&self, r: ply_mux::Rect) -> [f32; 4] {
        [
            r.x as f32 * self.cell_width + self.padding,
            r.y as f32 * self.line_height + self.grid_top(),
            r.w as f32 * self.cell_width,
            r.h as f32 * self.line_height,
        ]
    }

    /// The lines between the tiled panes (`pane_dividers`); `slots` are
    /// their slots in px, in the order the tiled panes appear in `panes`.
    fn push_dividers(&mut self, panes: &[PaneRender], slots: &[[f32; 4]], window_focused: bool) {
        let focused = panes
            .iter()
            .filter(|p| !p.floating)
            .position(|p| p.is_focused)
            .filter(|_| window_focused);
        let chrome = self.chrome();
        let area = [
            0.0,
            chrome.top_reserve(),
            chrome.width,
            chrome.height - chrome.top_reserve() - chrome.bottom_reserve(),
        ];
        let t = self.scale_factor.max(1.0).round();
        // Two rows long: enough to catch the eye, short enough to read
        // as a corner rather than a line.
        let brackets = Brackets {
            len: (self.line_height * 2.0).round(),
            ruled: [
                chrome.tab_bar == TabBar::Top,
                chrome.tab_bar == TabBar::Bottom,
            ],
        };
        for s in pane_dividers(slots, focused, area, t, brackets) {
            let [x, y, w, h] = s.rect;
            self.rects.push(Rect {
                x,
                y,
                w,
                h,
                color: match s.edge {
                    PaneEdge::Active => self.theme.border_active,
                    PaneEdge::Inactive => self.theme.border_inactive,
                },
                ..Default::default()
            });
        }
    }

    fn update_pane(
        &mut self,
        pr: &PaneRender,
        win: &WindowRender,
        window_focused: bool,
        bleed: [f32; 2],
        coverage: Option<&std::collections::HashSet<(u16, u16)>>,
        view: Option<&crate::peek::Crop>,
    ) {
        let pane_w_px = pr.cell_rect.w as f32 * self.cell_width;
        let pane_h_px = pr.cell_rect.h as f32 * self.line_height;
        let pane_left = pr.cell_rect.x as f32 * self.cell_width + self.padding;
        let pane_top = pr.cell_rect.y as f32 * self.line_height + self.grid_top();

        // A peek shows its crop of the replica; a pane, its own screen.
        let (rows, cols) = match view {
            Some(v) => (v.rows, v.cols),
            None => pr.term.size(),
        };
        let current_revision = pr.term.revision();

        // --- Get-or-create per-pane state. One Buffer per row, with a
        // content hash so we only reshape rows that actually changed. The
        // whole-pane single-Buffer approach was the perf killer: every
        // content change triggered a `set_rich_text` over ~5000 cells which
        // took 600ms+ in release.
        let oversize_w = pane_w_px * 4.0;
        // The peek's rows are its own slot, not the pane's: they hold
        // another crop of it, and they go when the peek does.
        let mut state = match view {
            Some(_) => self.peek_state.take(),
            None => self.pane_state.remove(&pr.id),
        }
        .unwrap_or_else(|| PaneRenderState {
            rows: Vec::new(),
            drawn: Instant::now(),
            overall_revision: 0,
            last_pane_w_px: 0.0,
        });
        state.drawn = Instant::now();

        // Resize the row Vec to match the grid's row count. When growing,
        // ONLY allocate the new tail buffers — existing rows keep their
        // cached shape and hash so a decorations-toggle (which only adds /
        // removes ~1 row) doesn't trigger a full-pane reshape. Hash sentinel
        // u64::MAX guarantees the new rows reshape on their first frame.
        let target = rows as usize;
        match state.rows.len().cmp(&target) {
            std::cmp::Ordering::Less => {
                while state.rows.len() < target {
                    let mut buf = Buffer::new(
                        &mut self.font_system,
                        Metrics::new(self.font_size, self.line_height),
                    );
                    buf.set_size(&mut self.font_system, Some(oversize_w), None);
                    state.rows.push(RowRender {
                        buffer: buf,
                        content_hash: u64::MAX,
                        key: u64::MAX,
                        rects: Vec::new(),
                        has_content: false,
                    });
                }
            }
            std::cmp::Ordering::Greater => state.rows.truncate(target),
            std::cmp::Ordering::Equal => {}
        }

        // Pane width change → resize all row buffers and force reshape.
        let width_changed = (state.last_pane_w_px - pane_w_px).abs() > 0.5;
        if width_changed {
            for r in state.rows.iter_mut() {
                r.buffer
                    .set_size(&mut self.font_system, Some(oversize_w), None);
                r.content_hash = u64::MAX;
                r.key = u64::MAX;
            }
        }
        state.last_pane_w_px = pane_w_px;
        let _ = pane_h_px;

        // ---- A float's canvas and frame. Tiled panes have no frame of
        // their own: the lines between them are `push_dividers`'.
        let draw_focus_label = pr.is_focused && window_focused;
        if pr.floating {
            // Opaque canvas so whatever is underneath doesn't show through.
            self.rects.push(Rect {
                x: pane_left,
                y: pane_top,
                w: pane_w_px,
                h: pane_h_px,
                color: self.theme.bg,
                alpha: 1.0,
            });
            let color = if draw_focus_label {
                self.theme.border_active
            } else {
                self.theme.border_inactive
            };
            let t = self.scale_factor.max(1.0).round();
            let win = (self.config.width as f32, self.config.height as f32);
            for [x, y, w, h] in pane_border([pane_left, pane_top, pane_w_px, pane_h_px], t, win) {
                self.rects.push(Rect {
                    x,
                    y,
                    w,
                    h,
                    color,
                    ..Default::default()
                });
            }
        }
        // Per-pane labels live in the global title strip; nothing to draw on
        // the pane itself. (See `draw_title_strip` below.)
        let _ = win;

        // ---- Per-row processing: push rects always, build text + reshape
        // only for rows whose hash changed. Reshape work (set_rich_text +
        // shape_until_scroll) is deferred into `reshape_tasks` and executed
        // in parallel after the serial pass — that's the per-frame cost
        // bottleneck on heavy bursts (doom-emacs splash, kludge load) and
        // it scales nearly linearly with cores.
        let mut reshape_tasks: Vec<ReshapeTask> = Vec::new();
        // Interactive states that paint per-cell decorations we don't fold
        // into the row key: fall back to walking every row while they're
        // active (they're transient).
        let force_walk = pr.selection.is_some() || coverage.is_some() || !pr.highlights.is_empty();
        let look = RowLook {
            theme: &self.theme,
            cell_width: self.cell_width,
            line_height: self.line_height,
            scale_factor: self.scale_factor,
        };
        let marks = RowMarks {
            selection: pr.selection,
            highlights: pr.highlights,
            coverage,
            bleed,
        };
        // The peek reads the replica's absolute rows from its crop's
        // corner, leaving the pane's own view where it is.
        let cell_at = |row: u16, col: u16| match view {
            Some(v) => pr.term.abs_cell(v.top + row as u64, v.left + col),
            None => pr.term.cell(row, col),
        };
        for row in 0..rows {
            let row_top = pane_top + row as f32 * self.line_height;
            let revision = match view {
                // Which row of which pane, from which column: the slot
                // shows another row as the peek scrolls or moves on.
                Some(v) => pr.term.abs_row_revision(v.top + row as u64).map(|rev| {
                    let k = fnv_mix(rev, v.top + row as u64);
                    fnv_mix(fnv_mix(k, v.left as u64), pr.id.0)
                }),
                None => pr.term.row_revision(row),
            };
            // ---- Fast path: nothing about this row changed since we last
            // walked it. Replay the cached rects and move on.
            let row_key = if force_walk {
                u64::MAX
            } else {
                match revision {
                    None => u64::MAX,
                    Some(rev) => {
                        let mut k = fnv_mix(0xcbf29ce484222325, rev);
                        k = fnv_mix(k, pane_w_px.to_bits() as u64);
                        // The edge columns' run into the side padding.
                        k = fnv_mix(k, bleed[0].to_bits() as u64);
                        k = fnv_mix(k, bleed[1].to_bits() as u64);
                        k
                    }
                }
            };
            if row_key != u64::MAX && state.rows[row as usize].key == row_key {
                self.stat_rows_cached += 1;
                let cached = &state.rows[row as usize].rects;
                self.rects.extend(cached.iter().map(|r| Rect {
                    x: r.x + pane_left,
                    y: r.y + row_top,
                    ..*r
                }));
                continue;
            }
            self.stat_rows_walked += 1;
            if row_key == u64::MAX {
                self.stat_rows_walked_why |= 1;
            } else if state.rows[row as usize].key == u64::MAX {
                self.stat_rows_walked_why |= 2;
            } else {
                self.stat_rows_walked_why |= 4;
            }
            let rects_start = self.rects.len();
            // Compute a content hash for the row. Includes cell content +
            // colors + flags, plus cursor state for the cursor's row and
            // selection markers for any selected cells — that way any visual
            // change to the row (typed char, cursor blink toggle on the
            // cursor row, selection move) invalidates the cache.
            let mut row_hash: u64 = 0xcbf29ce484222325;
            for col in 0..cols {
                let cell = cell_at(row, col);
                row_hash = fnv_mix(row_hash, cell_key(cell));
                if pr.selection.map(|s| s.contains(col, row)).unwrap_or(false) {
                    row_hash = fnv_mix(row_hash, 0x1111_2222_3333_4444);
                }
                // Coverage state participates in the row's content hash so
                // an image arriving / leaving forces the affected rows to
                // reshape — otherwise the glyphs that were behind the
                // image would stay cached as "blanks" after eviction.
                if coverage.map(|s| s.contains(&(col, row))).unwrap_or(false) {
                    row_hash = fnv_mix(row_hash, 0xa1b2_c3d4_e5f6_0789);
                }
            }

            let needs_reshape = state.rows[row as usize].content_hash != row_hash;
            let at = RowAt {
                row,
                cols,
                x: pane_left,
                y: row_top,
                cut_left: view.is_some_and(|v| v.left > 0),
            };
            let (row_has_content, text) = walk_row(
                &|col| cell_at(row, col),
                at,
                look,
                marks,
                needs_reshape,
                &mut self.rects,
            );
            if let Some(t) = text {
                reshape_tasks.push(ReshapeTask {
                    row_idx: row,
                    text: t.text,
                    spans: t.spans,
                    cells: t.cells,
                    new_hash: row_hash,
                });
            }
            let rr = &mut state.rows[row as usize];
            rr.has_content = row_has_content;
            rr.key = row_key;
            rr.rects.clear();
            rr.rects
                .extend(self.rects[rects_start..].iter().map(|r| Rect {
                    x: r.x - pane_left,
                    y: r.y - row_top,
                    ..*r
                }));
        }

        // ---- Parallel pass: shape rows that need reshape using a
        // thread-local `FontSystem` per rayon worker. Cosmic-text's
        // `set_rich_text` + `shape_until_scroll` are the bulk of per-frame
        // cost on a wide grid; doing them concurrently turns a 250 ms tail
        // frame on doom-emacs's splash into ~30 ms on an 8-core machine.
        let t_reshape = std::time::Instant::now();
        let n_reshape = reshape_tasks.len() as u32;
        if !reshape_tasks.is_empty() {
            let default_color = self.theme.fg;
            let family: Arc<str> = self.family.clone();
            let slant = self.slant;
            let (cell_width, font_size, line_height) =
                (self.cell_width, self.font_size, self.line_height);
            let snap = glyph_snap();
            let trace_reshape = latency_trace();
            let tasks_by_row: HashMap<u16, &ReshapeTask> =
                reshape_tasks.iter().map(|t| (t.row_idx, t)).collect();
            state
                .rows
                .par_iter_mut()
                .enumerate()
                .for_each(|(idx, row_render)| {
                    let row_idx = idx as u16;
                    let Some(task) = tasks_by_row.get(&row_idx) else {
                        return;
                    };
                    let shaper = RowShaper {
                        family: &family,
                        slant,
                        default_color,
                        cell_width,
                        font_size,
                        line_height,
                        snap,
                    };
                    with_thread_font_system(|fs| {
                        let t_sh = std::time::Instant::now();
                        shaper.shape(
                            fs,
                            &mut row_render.buffer,
                            &task.text,
                            &task.spans,
                            &task.cells,
                        );
                        if trace_reshape {
                            SHAPE_US.fetch_add(
                                t_sh.elapsed().as_micros() as u64,
                                std::sync::atomic::Ordering::Relaxed,
                            );
                            SHAPE_CHARS.fetch_add(
                                task.text.len() as u64,
                                std::sync::atomic::Ordering::Relaxed,
                            );
                            SHAPE_SPANS.fetch_add(
                                task.spans.len() as u64,
                                std::sync::atomic::Ordering::Relaxed,
                            );
                        }
                    });
                    row_render.content_hash = task.new_hash;
                });
        }

        if n_reshape > 0 {
            self.stat_reshape_us += t_reshape.elapsed().as_micros() as u64;
            self.stat_rows_reshaped += n_reshape;
        }
        state.overall_revision = current_revision;
        match view {
            Some(_) => self.peek_state = Some(state),
            None => {
                self.pane_state.insert(pr.id, state);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SpanEntry {
    range: std::ops::Range<usize>,
    color: [u8; 3],
    bold: bool,
    italic: bool,
}

/// Pixel size to actually draw the image at. `c=`/`r=` from the Kitty
/// protocol override the natural pixel size; when absent we fall back
/// to 1:1 pixels.
fn effective_image_size(dec: &DecodedImage, cell_w: f32, line_h: f32) -> (f32, f32) {
    let w = if dec.cells_w > 0 {
        dec.cells_w as f32 * cell_w
    } else {
        dec.width as f32
    };
    let h = if dec.cells_h > 0 {
        dec.cells_h as f32 * line_h
    } else {
        dec.height as f32
    };
    (w, h)
}

/// Cell-rect footprint of one image — used to suppress glyphs + bg
/// rects under the picture. Mirrors `effective_image_size` but rounded
/// up so a sub-cell sliver of an image still claims its cell.
fn effective_image_cells(dec: &DecodedImage, cell_w: f32, line_h: f32) -> (u16, u16) {
    let cw = if dec.cells_w > 0 {
        dec.cells_w
    } else {
        ((dec.width as f32 / cell_w).ceil() as u16).max(1)
    };
    let ch = if dec.cells_h > 0 {
        dec.cells_h
    } else {
        ((dec.height as f32 / line_h).ceil() as u16).max(1)
    };
    (cw, ch)
}

/// Walk one terminal row left-to-right and pack adjacent cells with the same
/// `(fg, bold, italic)` into a single span. Returns the flattened row text and
/// the run list (used by `set_rich_text`). Pure — does no rendering — so the
/// span-building can be unit-tested without spinning up glyphon/wgpu.
/// The strip's one-row chip band and where it starts: the band is the
/// natural row height, centred when the native title bar makes the strip
/// taller than that.
/// Cells of padding inside each strip pill, either side of its label.
const TAB_PAD: usize = 1;
/// A mark's span kind: `base` for ✓, `base + 1` for ✗, `base + 2` for •.
fn mark_kind(m: ply_protocol::Mark, base: u8) -> u8 {
    base + match m {
        ply_protocol::Mark::Done => 0,
        ply_protocol::Mark::Failed => 1,
        ply_protocol::Mark::Attention => 2,
    }
}

/// A mark's colour (`mark_kind` less its base): the theme's green, red
/// and yellow, so it reads with the rest of the palette.
/// The peek panel's quads under its text, in px: an opaque card (window
/// transparency or not: the panes under it must not show through what
/// is being read), the title strip, an accent frame, the picker's
/// highlighted row, and the screen's background for the replica.
fn peek_frame(
    [x, y, w, h]: [f32; 4],
    screen: Option<[f32; 4]>,
    select_line: Option<usize>,
    theme: &ThemeColors,
    hair: f32,
    lh: f32,
) -> Vec<Rect> {
    let fill = |x, y, w, h, color| Rect {
        x,
        y,
        w,
        h,
        color,
        alpha: 1.0,
    };
    let accent = theme.border_active;
    let mut v = vec![
        fill(x, y, w, h, theme.palette_bg),
        // The sidebar's quiet tint, which its accent text reads on.
        fill(x, y, w, lh, sidebar_highlight(theme)),
        fill(x, y, w, hair, accent),
        fill(x, y + h - hair, w, hair, accent),
        fill(x, y, hair, h, accent),
        fill(x + w - hair, y, hair, h, accent),
    ];
    if let Some(line) = select_line {
        let ry = y + line as f32 * lh;
        v.push(fill(
            x + hair,
            ry,
            (w - hair * 2.0).max(0.0),
            lh,
            sidebar_highlight(theme),
        ));
        v.push(fill(x + hair, ry, hair * 2.0, lh, accent));
    }
    if let Some([sx, sy, sw, sh]) = screen {
        v.push(fill(sx, sy, sw, sh, theme.bg));
    }
    v
}

/// The peek card's text attributes, in `peek::style`'s order.
fn peek_attrs<'a>(theme: &ThemeColors, base: Attrs<'a>) -> [Attrs<'a>; 8] {
    let rgb = |c: [u8; 3]| Color::rgb(c[0], c[1], c[2]);
    let bold = |c: [u8; 3]| base.color(rgb(c)).weight(Weight::BOLD);
    let fg = theme.palette_fg;
    [
        bold(theme.border_active),
        base.color(Color::rgba(fg[0], fg[1], fg[2], 0x99)),
        base.color(rgb(fg)),
        bold(theme.ansi[2]),
        bold(mark_rgb(theme, 1)),
        bold(mark_rgb(theme, 0)),
        bold(mark_rgb(theme, 1)),
        bold(mark_rgb(theme, 2)),
    ]
}

/// What `walk_row` draws a row's cells with.
#[derive(Clone, Copy)]
struct RowLook<'a> {
    theme: &'a ThemeColors,
    cell_width: f32,
    line_height: f32,
    scale_factor: f32,
}

/// What lies over a pane's cells this frame (a selection, search
/// matches, pictures) and how far its edge cells' backgrounds run.
#[derive(Clone, Copy, Default)]
struct RowMarks<'a> {
    selection: Option<&'a Selection>,
    highlights: &'a [(u16, u16, u16, bool)],
    coverage: Option<&'a std::collections::HashSet<(u16, u16)>>,
    bleed: [f32; 2],
}

/// Which row `walk_row` draws, how wide, and where its first cell's
/// top left corner is, in px.
#[derive(Clone, Copy)]
struct RowAt {
    row: u16,
    cols: u16,
    x: f32,
    y: f32,
    /// The row starts at a column other than its first (the peek's
    /// crop): a wide character's right half there is drawn as a blank
    /// instead of being skipped, which would pull the row a cell left.
    cut_left: bool,
}

/// A row's text, for `RowShaper::shape`.
struct RowText {
    text: String,
    spans: Vec<SpanEntry>,
    cells: Vec<CellRange>,
}

/// One row of a pane as every frame draws it, the panes' and the peek's
/// alike: its cell quads (backgrounds, underlines, strikes) pushed to
/// `rects`, and with `shape` its text for the shaper. Returns whether the
/// row has anything to draw, and the text.
fn walk_row<'c>(
    cell_at: &dyn Fn(u16) -> Option<&'c ply_term::Cell>,
    at: RowAt,
    look: RowLook,
    marks: RowMarks,
    shape: bool,
    rects: &mut Vec<Rect>,
) -> (bool, Option<RowText>) {
    let theme = look.theme;
    let (row, cols) = (at.row, at.cols);
    let mut text = String::new();
    let mut spans: Vec<SpanEntry> = Vec::new();
    let mut cells: Vec<CellRange> = Vec::new();
    let mut run_start: usize = 0;
    let mut run_color: Option<[u8; 3]> = None;
    let mut run_bold = false;
    let mut run_italic = false;
    // Tracks whether the current run is all whitespace. We split on
    // whitespace/visible transitions so no span ends with trailing
    // whitespace — glyphon 0.6 / cosmic-text 0.12's Basic shaper
    // mis-applies per-span colours when adjacent spans share a
    // whitespace boundary inside a colored run. Splitting here lets
    // us stay on cheap Basic shaping (vs HarfBuzz-level Advanced).
    let mut run_is_ws = false;
    let mut row_has_content = false;

    for col in 0..cols {
        let cell = cell_at(col);
        // The right half of a wide character is rendered by the left
        // half — skip it entirely so we don't emit a phantom space
        // that pushes everything after the wide glyph one cell over.
        if cell.is_some_and(|c| c.is_wide_continuation()) && !(at.cut_left && col == 0) {
            continue;
        }
        let is_wide = cell.is_some_and(|c| c.is_wide());
        let span_cells: f32 = if is_wide { 2.0 } else { 1.0 };
        // Borrow the glyph as `&str` instead of allocating a fresh
        // String per cell — a maximised 76×302 reshape allocated
        // ~23k Strings per frame here, all to feed a `push_str`.
        let (fg, bg, bold, italic, contents): (_, _, _, _, &str) = match cell {
            Some(c) => {
                let (fg, bg) = palette::resolve_fg_bg(c, theme);
                let raw = c.contents();
                // SGR 8 (hidden): paint the cell's bg, no glyph.
                let glyph: &str = if raw.is_empty() || c.hidden() {
                    " "
                } else {
                    raw
                };
                (fg, bg, c.bold(), c.italic(), glyph)
            }
            None => (theme.fg, theme.bg, false, false, " "),
        };
        // Cells under a Kitty graphics image render as blanks
        // with no bg fill — the image draws between bg quads and
        // glyphs, so we just have to make sure no glyph or per-
        // cell bg layer sits on top of the picture. Cursor/
        // selection/underline rects still emit so the user can
        // move the cursor across an image.
        let covered = marks.coverage.is_some_and(|s| s.contains(&(col, row)));
        let contents: &str = if covered { " " } else { contents };
        let bg = if covered { theme.bg } else { bg };

        let is_selected = marks
            .selection
            .map(|s| {
                if !s.contains(col, row) {
                    return false;
                }
                // Block-mode skips trailing blanks: a cell with no
                // glyph or default whitespace inside the rectangle
                // stays unhighlighted, so you visually see exactly
                // what `y` will yank.
                if s.mode == crate::selection::SelectionMode::Block {
                    let blank = cell
                        .map(|c| {
                            let raw = c.contents();
                            raw.is_empty() || raw == " "
                        })
                        .unwrap_or(true);
                    if blank {
                        return false;
                    }
                }
                true
            })
            .unwrap_or(false);

        let highlight = marks
            .highlights
            .iter()
            .find(|(r, c, len, _)| *r == row && col >= *c && col < c + len)
            .map(|(_, _, _, current)| *current);
        let (effective_fg, effective_bg) = match highlight {
            // Current match: accent block, glyph in bg colour.
            Some(true) => (theme.bg, theme.border_active),
            Some(false) => (fg, theme.selection),
            None if is_selected => (fg, theme.selection),
            None => (fg, bg),
        };

        let cell_x = at.x + col as f32 * look.cell_width;
        let cell_y = at.y;

        let cell_w_px = look.cell_width * span_cells;
        if effective_bg != theme.bg {
            let overlap = if dial_back() { 0.0 } else { 1.0 };
            // The program's own background (not a selection or a
            // match) runs on to the window's edge: `edge_bleed`.
            let own = highlight.is_none() && !is_selected;
            let left = if own && col == 0 { marks.bleed[0] } else { 0.0 };
            let right = if own && col + span_cells as u16 >= cols {
                marks.bleed[1].max(overlap)
            } else {
                overlap
            };
            rects.push(Rect {
                x: cell_x - left,
                y: cell_y,
                w: left + cell_w_px + right,
                h: look.line_height + overlap,
                color: effective_bg,
                ..Default::default()
            });
        }

        // Underline rendering for cells flagged with SGR underline.
        // Skip cells with no visible glyph (empty or whitespace-only)
        // — doom-emacs sets UNDERLINE once and then paints whole rows
        // of " " across the dashboard without clearing it, which
        // produces a 2-px stripe on every cell row if we draw under
        // empty cells. Ghostty and most modern terminals only paint
        // the underline beneath an actual glyph.
        if let Some(c) = cell
            && c.underline()
            && !covered
        {
            let raw = c.contents();
            let has_glyph = !raw.is_empty() && raw != " ";
            if has_glyph {
                let color = match c.underline_color() {
                    ply_term::Color::Default => effective_fg,
                    other => crate::palette::term_color_to_rgb(other, true, theme),
                };
                push_underline(
                    rects,
                    look.scale_factor,
                    look.line_height,
                    c.underline_style(),
                    cell_x,
                    cell_y,
                    cell_w_px,
                    color,
                );
            }
        }
        // SGR 9 strikethrough: a bar through the x-height.
        if let Some(c) = cell
            && c.strikethrough()
            && !covered
        {
            let raw = c.contents();
            if !raw.is_empty() && raw != " " {
                let t = look.scale_factor.max(1.0).round();
                rects.push(Rect {
                    x: cell_x,
                    y: (cell_y + look.line_height * 0.55 - t / 2.0).round(),
                    w: cell_w_px,
                    h: t,
                    color: effective_fg,
                    ..Default::default()
                });
            }
        }

        // Track whether the row has any visible content. Blank rows
        // (all default fg/bg, no glyph, no styling) skip TextArea
        // submission below — cosmic-text's per-buffer prepare cost is
        // non-trivial and most of a fresh terminal grid is empty.
        if !row_has_content {
            let blank_glyph = contents == " " || contents.is_empty();
            let is_default = blank_glyph
                && effective_bg == theme.bg
                && effective_fg == theme.fg
                && !bold
                && !italic;
            if !is_default {
                row_has_content = true;
            }
        }

        if shape {
            let style_key = (effective_fg, bold, italic);
            let is_ws = contents.is_empty() || contents == " ";
            let same_run = run_color == Some(style_key.0)
                && run_bold == style_key.1
                && run_italic == style_key.2
                && run_is_ws == is_ws;
            if !same_run {
                if let Some(color) = run_color
                    && text.len() > run_start
                {
                    spans.push(SpanEntry {
                        range: run_start..text.len(),
                        color,
                        bold: run_bold,
                        italic: run_italic,
                    });
                }
                run_start = text.len();
                run_color = Some(style_key.0);
                run_bold = style_key.1;
                run_italic = style_key.2;
                run_is_ws = is_ws;
            }
            let start = text.len() as u32;
            text.push_str(contents);
            cells.push(CellRange {
                start,
                end: text.len() as u32,
                cols: span_cells as u8,
            });
        }
    }
    if !shape {
        return (row_has_content, None);
    }
    // Finalize the last run of this row.
    if let Some(c) = run_color
        && text.len() > run_start
    {
        spans.push(SpanEntry {
            range: run_start..text.len(),
            color: c,
            bold: run_bold,
            italic: run_italic,
        });
    }
    (row_has_content, Some(RowText { text, spans, cells }))
}

fn mark_rgb(theme: &ThemeColors, which: u8) -> [u8; 3] {
    match which {
        0 => theme.ansi[2],
        1 => theme.ansi[1],
        _ => theme.ansi[3],
    }
}

/// Spaces between two tabs in the strip.
const TAB_GAP: usize = 1;
/// A tab name longer than this is cut with `…`.
const TAB_NAME_MAX: usize = 16;

/// Blend two colours, `t` of `a`.
fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let m = |x: u8, y: u8| (x as f32 * t + y as f32 * (1.0 - t)).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

/// `s` cut to `max` chars, the last one an ellipsis when it was longer.
pub(crate) fn truncate_chars(s: &str, max: usize) -> std::borrow::Cow<'_, str> {
    if s.chars().count() > max {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t.into()
    } else {
        s.into()
    }
}

/// The staged diff path as the strip and the popup show it: its tail,
/// cut on char boundaries (a fixed byte offset could land inside a
/// multi-byte char and panic).
fn staged_tail(staged: &str) -> std::borrow::Cow<'_, str> {
    let n_chars = staged.chars().count();
    if n_chars > 40 {
        let tail: String = staged.chars().skip(n_chars - 39).collect();
        format!("…{tail}").into()
    } else {
        staged.into()
    }
}

/// The strip's text and where its pills go. Byte ranges into `text`;
/// the strip is monospace, so a range's start also places its pill.
struct StripText {
    text: String,
    /// `(range, kind)`: 0 label-inactive, 1 label-active, 2 padding,
    /// 3 meta, 4 notice, 5 / 6 / 7 a tab's ✓ / ✗ / • mark.
    spans: Vec<(std::ops::Range<usize>, u8)>,
    /// Tab labels: `(range, active, hit-box key)`, the key being the
    /// tab's index. The range takes in the tab's mark.
    tabs: Vec<(std::ops::Range<usize>, bool, String)>,
    session: Option<std::ops::Range<usize>>,
    /// Status chips: `(range, on the accent)`.
    chips: Vec<(std::ops::Range<usize>, bool)>,
}

impl StripText {
    /// `range` as columns: where it starts and how wide it is. Ranges
    /// are bytes, and a tab's mark (or a cut name's `…`) is one column
    /// of three bytes.
    fn cols(&self, range: &std::ops::Range<usize>) -> (usize, usize) {
        (
            self.text[..range.start].chars().count(),
            self.text[range.clone()].chars().count(),
        )
    }

    /// Append `s` as one span of `kind`; returns its range.
    fn push(&mut self, s: &str, kind: u8) -> std::ops::Range<usize> {
        let start = self.text.len();
        self.text.push_str(s);
        self.spans.push((start..self.text.len(), kind));
        start..self.text.len()
    }
}

/// Compose the strip: "<session> <tab1> <tab2> … <chips> <meta> · diff
/// · notice". One string + rich-text spans keep cosmic-text happy (one
/// buffer per frame); per-tab pills align with each label via the
/// monospace cell width. zellij-style: every label sits in a rounded
/// pill — the session in green, the active tab on the accent with dark
/// text, inactive tabs on a soft grey. `meta` is the focused pane's
/// label, already spaced.
fn compose_strip(win: &WindowRender, meta: &str) -> StripText {
    let mut st = StripText {
        text: String::new(),
        spans: Vec::new(),
        tabs: Vec::new(),
        session: None,
        chips: Vec::new(),
    };
    let pad = " ".repeat(TAB_PAD);

    // Session name leads the strip in its own pill, then the tabs.
    if let Some(session) = win.session
        && !win.tabs.is_empty()
    {
        st.push(" ", 2);
        st.session = Some(st.push(session, 1));
        st.push("   ", 2);
    }
    for (i, s) in win.tabs.iter().enumerate() {
        if i > 0 {
            st.push(&" ".repeat(TAB_GAP), 2);
        }
        st.push(&pad, 2);
        // Unnamed tabs carry their index as the name — show "Tab 1". A
        // tab the user named shows just that name: the index is what
        // the name replaced.
        let label = if s.name.is_empty() || s.name == (i + 1).to_string() {
            format!("Tab {}", i + 1)
        } else {
            s.name.clone()
        };
        let kind = if s.active { 1 } else { 0 };
        let r = st.push(&truncate_chars(&label, TAB_NAME_MAX), kind);
        // What happened there while nobody looked, inside the pill.
        let end = match s.mark {
            Some(m) => {
                st.push(" ", kind);
                st.push(crate::marks::symbol(m), mark_kind(m, 5)).end
            }
            None => r.end,
        };
        st.tabs.push((r.start..end, s.active, i.to_string()));
        st.push(&pad, 2);
    }
    // Fallback when daemon hasn't replied yet: show the current
    // session as a single label so the strip isn't empty.
    if win.tabs.is_empty()
        && let Some(s) = win.session
    {
        st.push(&pad, 2);
        let r = st.push(s, 1);
        st.tabs.push((r, true, s.to_string()));
        st.push(&pad, 2);
    }

    // Status chips after the tabs — key mode on the accent, ZOOM / SYNC
    // / MASTER on grey — then a dim readout of the focused pane. If
    // there's not enough width, cosmic-text clips on the right edge of
    // the buffer and that's OK.
    let mut chips: Vec<(String, bool)> = Vec::new();
    if let Some(m) = win.key_mode {
        chips.push((m.to_uppercase(), true));
    }
    if win.zoomed {
        chips.push(("ZOOM".into(), false));
    }
    if win.sync {
        chips.push(("SYNC".into(), false));
    }
    if win.master {
        let label = match win.masters {
            0 | 1 => "MASTER".to_string(),
            n => format!("MASTER×{n}"),
        };
        chips.push((label, false));
    }
    if !chips.is_empty() {
        st.push("   ", 2);
    }
    for (label, accent_chip) in &chips {
        st.push(" ", 2);
        let r = st.push(label, 1);
        st.chips.push((r, *accent_chip));
        st.push("  ", 2);
    }
    st.push(meta, 3);
    if let Some(staged) = win.diff_staged {
        let extra = format!("  ·  diff staged: {}  (c to cancel)", staged_tail(staged));
        st.push(&extra, 3);
    }
    if let Some(n) = win.notice {
        st.push("  ·  ", 2);
        st.push(n, 4);
    }
    st
}

/// Each tab pill's click target, `(key, [x, y, w, h])`: one cell of
/// padding either side of the label, the strip's full height bar the
/// hairline on its grid-facing edge.
fn strip_tab_bounds(
    st: &StripText,
    chrome: &Chrome,
    x0: f32,
    hairline: f32,
) -> Vec<(String, [f32; 4])> {
    let Some(strip_y) = chrome.strip_y() else {
        return Vec::new();
    };
    let h = chrome.strip_h() - hairline;
    let y = if chrome.tab_bar == TabBar::Top {
        strip_y
    } else {
        strip_y + hairline
    };
    let cw = chrome.cell.0;
    let pad_px = TAB_PAD as f32 * cw;
    st.tabs
        .iter()
        .map(|(range, _, key)| {
            let (col, len) = st.cols(range);
            let x = x0 + col as f32 * cw - pad_px;
            let w = len as f32 * cw + pad_px * 2.0;
            (key.clone(), [x, y, w, h])
        })
        .collect()
}

/// What the hidden bar's popup card says: the session and its tabs, the
/// staged diff, a daemon notice — a line each, and only those with
/// something to say. Monospace: `active` places the active tab's pill.
#[derive(Debug)]
struct PopupText {
    text: String,
    /// `(range, kind)`: 0 session, 1 tab number, 2 tab name, 3 dim,
    /// 4 active tab, 5 notice, 6 meta.
    spans: Vec<(std::ops::Range<usize>, u8)>,
    /// The active tab's label as `(line, first column, columns)`.
    active: Option<(usize, usize, usize)>,
    /// The widest line, in columns.
    cols: usize,
    lines: usize,
    /// Column the next push lands on, while composing.
    col: usize,
}

impl PopupText {
    /// Append `s` as one span of `kind` ("\n" ends a line); returns the
    /// column after it.
    fn push(&mut self, s: &str, kind: u8) -> usize {
        if s == "\n" {
            self.cols = self.cols.max(self.col);
            self.lines += 1;
            self.col = 0;
        } else {
            self.col += s.chars().count();
        }
        let start = self.text.len();
        self.text.push_str(s);
        self.spans.push((start..self.text.len(), kind));
        self.col
    }

    /// Start a new line unless nothing has been written yet.
    fn new_line(&mut self) {
        if !self.text.is_empty() {
            self.push("\n", 3);
        }
    }
}

/// The popup that stands in for a hidden tab bar, or `None` when the
/// bar is drawn (it says all of this itself) or there is nothing to say.
fn compose_popup(win: &WindowRender, tab_bar: TabBar) -> Option<PopupText> {
    if tab_bar.strip() {
        return None;
    }
    let tabs_line = win.tab_popup && (win.session.is_some() || !win.tabs.is_empty());
    if !tabs_line && win.diff_staged.is_none() && win.notice.is_none() {
        return None;
    }
    let mut p = PopupText {
        text: String::new(),
        spans: Vec::new(),
        active: None,
        cols: 0,
        lines: 0,
        col: 0,
    };
    if tabs_line {
        if let Some(s) = win.session {
            p.push(s, 0);
        }
        for (i, t) in win.tabs.iter().enumerate() {
            // At least two spaces between labels: the active one's pill
            // reaches a cell beyond its label on each side.
            if i > 0 || win.session.is_some() {
                p.push(if i == 0 { "   " } else { "  " }, 3);
            }
            let num = (i + 1).to_string();
            // An unnamed tab carries its index as its name; the number
            // already says that.
            let name = (!t.name.is_empty() && t.name != num)
                .then(|| truncate_chars(&t.name, TAB_NAME_MAX));
            let (nk, sk, tk) = if t.active { (4, 4, 4) } else { (1, 3, 2) };
            let line = p.lines;
            let start = p.col;
            let mut end = p.push(&num, nk);
            if let Some(name) = name {
                p.push(" ", sk);
                end = p.push(&name, tk);
            }
            if t.active {
                p.active = Some((line, start, end - start));
            }
        }
    }
    if let Some(staged) = win.diff_staged {
        p.new_line();
        let line = format!("diff staged: {}  (c to cancel)", staged_tail(staged));
        p.push(&line, 6);
    }
    if let Some(n) = win.notice {
        p.new_line();
        p.push(n, 5);
    }
    p.cols = p.cols.max(p.col);
    p.lines += 1;
    Some(p)
}

/// The badge in the bottom-right corner. With the bar hidden: the
/// sticky key mode you are in (keys repeat until Esc, so it matters that
/// you know), and SYNC (every keystroke goes to every pane of the tab).
/// Whatever the bar: the pane marks of every session, counted ("✗ 2✓"),
/// the one place a window shows what finished in a session it isn't on.
/// `(text, chips, marks)`: each chip's byte range and whether it takes
/// the accent, and each mark's range in the marks chip; `None` when
/// there is nothing to show.
type Badge = (
    String,
    Vec<(std::ops::Range<usize>, bool)>,
    Vec<(std::ops::Range<usize>, ply_protocol::Mark)>,
);

fn compose_badge(win: &WindowRender, tab_bar: TabBar) -> Option<Badge> {
    let hidden = !tab_bar.strip();
    let mode = win.key_mode.filter(|_| win.sticky_mode && hidden);
    let sync = win.sync && hidden;
    if mode.is_none() && !sync && win.marks.is_empty() {
        return None;
    }
    let mut text = String::new();
    let mut chips = Vec::new();
    // Pills reach a cell past their label each side.
    let gap = |text: &mut String| {
        if !text.is_empty() {
            text.push_str("   ");
        }
    };
    for (label, accent) in [
        (mode.map(str::to_uppercase), true),
        (sync.then(|| "SYNC".to_string()), false),
    ] {
        let Some(label) = label else { continue };
        gap(&mut text);
        let start = text.len();
        text.push_str(&label);
        chips.push((start..text.len(), accent));
    }
    let mut marks = Vec::new();
    if !win.marks.is_empty() {
        gap(&mut text);
        let start = text.len();
        for (i, (part, m)) in win.marks.iter().enumerate() {
            if i > 0 {
                text.push(' ');
            }
            let at = text.len();
            text.push_str(part);
            marks.push((at..text.len(), *m));
        }
        chips.push((start..text.len(), false));
    }
    Some((text, chips, marks))
}

/// The widest a toast gets, in cells, margins included: a desktop
/// banner's width (dunst's default is 300 px), room for a sentence a
/// line without hiding much of the pane under it.
const TOAST_MAX_COLS: u16 = 52;
/// A grid smaller than this shows no toasts: a card that can't say
/// anything legible would only hide the pane.
const TOAST_MIN_GRID: (u16, u16) = (30, 6);
/// The most lines a toast's title and body wrap over; past that the last
/// one ends in `…`. A banner shows the whole message: so does the toast,
/// up to here.
const TOAST_TITLE_LINES: usize = 2;
const TOAST_BODY_LINES: usize = 4;
/// The stack's last line, dim, right-aligned.
const TOAST_HINT: &str = "Esc dismiss";

/// The toast stack, in grid cells: one card in the grid's top-right
/// corner a cell in from the right edge, each toast under the one
/// before (newest on top) — its title, its body, then where it came
/// from, as a desktop banner reads — and the hint line under the last.
/// A toast is as tall as its text wraps to. The text is one string, a
/// line per row, for one buffer.
#[derive(Debug)]
struct ToastStack {
    /// The whole card.
    rect: ply_mux::Rect,
    /// Each toast's rows, the pane it came from and its tone, top down.
    boxes: Vec<(PaneId, ply_mux::Rect, crate::toast::Tone)>,
    /// The hint line.
    footer: ply_mux::Rect,
    text: String,
    /// `(range, kind)`: 0 / 1 / 2 a done / failed / attention title, 3
    /// the place, 4 the body, 5 the hint. Every byte of `text` is in one,
    /// the line breaks too: glyphon drops bytes no span covers, and the
    /// lines then run together into one (they did, up to 3.32).
    spans: Vec<(std::ops::Range<usize>, u8)>,
}

impl ToastStack {
    /// The card's text, a line per row, as the cells show it.
    #[cfg(test)]
    fn lines(&self) -> Vec<&str> {
        self.text.split('\n').collect()
    }
}

/// `s` in lines of at most `width` chars, broken at spaces (a word
/// longer than a line is broken where the line ends), at most `max`
/// lines; the last of those ends in `…` when there was more.
fn wrap_toast(s: &str, width: usize, max: usize) -> Vec<String> {
    if width == 0 || max == 0 {
        return Vec::new();
    }
    let chars: Vec<char> = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .collect();
    let mut lines = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if lines.len() + 1 == max {
            let rest: String = chars[at..].iter().collect();
            lines.push(truncate_chars(&rest, width).into_owned());
            break;
        }
        let end = (at + width).min(chars.len());
        // The rest fits, or the line ends just before a space: take it
        // whole; else back to the line's last space, unless the word is
        // longer than the line.
        let cut = if end == chars.len() || chars[end] == ' ' {
            end
        } else {
            match chars[at..end].iter().rposition(|&c| c == ' ') {
                Some(i) if i > 0 => at + i,
                _ => end,
            }
        };
        lines.push(chars[at..cut].iter().collect::<String>());
        at = cut;
        while chars.get(at) == Some(&' ') {
            at += 1;
        }
    }
    lines
}

/// One toast's lines at a width: title, body, place.
type ToastLines = (Vec<String>, Vec<String>, String);

fn toast_lines(t: &ToastView, inner: usize, title_max: usize, body_max: usize) -> ToastLines {
    (
        wrap_toast(t.title, inner, title_max),
        wrap_toast(t.body, inner, body_max),
        truncate_chars(t.place, inner).into_owned(),
    )
}

fn toast_height(l: &ToastLines) -> u16 {
    (l.0.len() + l.1.len() + 1) as u16
}

/// Lay out `toasts` (newest first) on a `cols` × `rows` grid, keeping
/// left of `min_left` clear (the tab sidebar). As wide as the longest
/// line up to `TOAST_MAX_COLS`, never wider than the grid less a cell
/// each side. The title wraps over up to two lines and the body up to
/// four, and only past that is either cut with `…`; the place is one
/// line under them. The newest toasts, as many as fit whole above the
/// hint line and never more than `toast::MAX_SHOWN`; the newest always
/// shows, its body shortened to the rows there are. The hint line counts
/// the rest ("+2 more · Esc dismiss"), which show as newer ones are
/// dismissed. `None` when there are none or the grid is too small to say
/// anything.
fn compose_toasts(toasts: &[ToastView], cols: u16, rows: u16, min_left: u16) -> Option<ToastStack> {
    if toasts.is_empty() || cols < TOAST_MIN_GRID.0 || rows < TOAST_MIN_GRID.1 {
        return None;
    }
    // One cell of margin inside the card each side, and one outside it
    // on the right and on the left (between it and the sidebar).
    let room = cols.saturating_sub(min_left + 2) as usize;
    let longest = |shown: &[ToastView]| {
        shown
            .iter()
            .flat_map(|t| [t.title, t.place, t.body])
            .map(|s| s.chars().count())
            .max()
            .unwrap_or(0)
    };
    let width = |longest: usize, hint: &str| {
        let hint = hint.chars().count();
        Some(
            (longest.max(hint) + 2)
                .min(TOAST_MAX_COLS as usize)
                .min(room),
        )
        .filter(|w| *w >= hint + 2)
    };
    // How many fit whole at a width, the hint line under them; the
    // newest always (shortened below if it must be).
    let fit = |inner: usize| {
        let mut used = 1u16;
        let mut n = 0;
        for t in toasts.iter().take(crate::toast::MAX_SHOWN) {
            let h = toast_height(&toast_lines(t, inner, TOAST_TITLE_LINES, TOAST_BODY_LINES));
            if used + h > rows {
                break;
            }
            used += h;
            n += 1;
        }
        n.max(1)
    };
    let candidates = toasts.len().min(crate::toast::MAX_SHOWN);
    let n = fit(width(longest(&toasts[..candidates]), TOAST_HINT)? - 2);
    let hidden = toasts.len() - n;
    // The count where it fits; where it doesn't, the plain hint. Sized
    // to what is shown: a toast that didn't fit doesn't widen the card,
    // and a card no wider wraps nothing that fitted into more rows.
    let counted = format!("+{hidden} more · {TOAST_HINT}");
    let (hint, w) = match (hidden, width(longest(&toasts[..n]), &counted)) {
        (1.., Some(w)) => (counted.as_str(), w),
        _ => (TOAST_HINT, width(longest(&toasts[..n]), TOAST_HINT)?),
    };
    let inner = w - 2;
    let (w, x) = (w as u16, cols - 1 - w as u16);
    let mut st = ToastStack {
        rect: ply_mux::Rect::new(x, 0, w, 0),
        boxes: Vec::with_capacity(n),
        footer: ply_mux::Rect::new(x, 0, w, 1),
        text: String::new(),
        spans: Vec::new(),
    };
    let push = |st: &mut ToastStack, s: &str, kind: u8| {
        // The line break goes in the line's own span.
        let start = st.text.len();
        if start > 0 {
            st.text.push('\n');
        }
        st.text.push_str(s);
        st.spans.push((start..st.text.len(), kind));
    };
    let mut y = 0u16;
    for (i, t) in toasts[..n].iter().enumerate() {
        let mut l = toast_lines(t, inner, TOAST_TITLE_LINES, TOAST_BODY_LINES);
        if i == 0 && toast_height(&l) + 1 > rows {
            // The newest in a short window: a line of title, the place,
            // and the body in what rows are left.
            l = toast_lines(t, inner, 1, (rows as usize).saturating_sub(3).max(1));
        }
        let h = toast_height(&l);
        st.boxes
            .push((t.pane, ply_mux::Rect::new(x, y, w, h), t.tone));
        let title = tone_index(t.tone);
        for line in &l.0 {
            push(&mut st, line, title);
        }
        for line in &l.1 {
            push(&mut st, line, 4);
        }
        push(&mut st, &l.2, 3);
        y += h;
    }
    push(&mut st, &format!("{hint:>inner$}"), 5);
    st.footer.y = y;
    st.rect.h = y + 1;
    Some(st)
}

/// The desktop banner the toast reads like (dunst's default card behind
/// `notify-send`, which the owner compared it with): white on this blue.
/// A theme's own blue is brought to its weight; this is the fallback.
const BANNER_BLUE: [u8; 3] = [0x28, 0x55, 0x77];
/// The toast's text: white, as on the banner.
const TOAST_TEXT: [u8; 3] = [0xff, 0xff, 0xff];
/// The text against the card: at least WCAG AAA for body text.
const TOAST_TEXT_CONTRAST: f32 = 7.0;
/// The dim lines (the place, the hint): still easy to read (AA).
const TOAST_DIM_CONTRAST: f32 = 4.5;
/// The tone stripe against the card: a mark that must be seen (WCAG's
/// non-text contrast).
const TOAST_TONE_CONTRAST: f32 = 3.0;

/// An sRGB channel in linear light, and back.
fn to_linear(v: u8) -> f32 {
    let v = v as f32 / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}

/// WCAG relative luminance.
fn luminance(c: [u8; 3]) -> f32 {
    0.2126 * to_linear(c[0]) + 0.7152 * to_linear(c[1]) + 0.0722 * to_linear(c[2])
}

/// WCAG contrast ratio of two colours, 1 to 21.
fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The toast's card: the theme's blue when it has one (its ANSI blue,
/// when that is a hue between cyan and violet with colour in it), at the
/// banner blue's luminance so white reads on it as well; else the banner
/// blue itself.
fn toast_card(theme: &ThemeColors) -> [u8; 3] {
    let c = theme.ansi[4];
    let [r, g, b] = c.map(|v| v as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let chroma = max - min;
    let hue = if chroma == 0.0 {
        0.0
    } else if max == b {
        60.0 * ((r - g) / chroma) + 240.0
    } else if max == g {
        60.0 * ((b - r) / chroma) + 120.0
    } else {
        (60.0 * ((g - b) / chroma) + 360.0) % 360.0
    };
    if max == 0.0 || chroma / max < 0.3 || !(185.0..=255.0).contains(&hue) {
        return BANNER_BLUE;
    }
    // Scaled in linear light: the hue stays, the weight is the banner's.
    let k = luminance(BANNER_BLUE) / luminance(c).max(1e-4);
    let mut card = c.map(|v| from_linear(to_linear(v) * k));
    // A clamped channel can leave it a shade light: darker until the
    // text reads on it as on the banner.
    while contrast(card, TOAST_TEXT) < TOAST_TEXT_CONTRAST + 0.5 {
        card = card.map(|v| (v as f32 * 0.92) as u8);
    }
    card
}

/// A tone's colour on the card: the marks' green ✓, red ✗ or yellow •,
/// made bright enough to stand out from the card (a light theme's dark
/// red on a dark blue would hide a failure): first the same hue at full
/// brightness, then toward white only as far as it must go.
fn toast_tone(theme: &ThemeColors, card: [u8; 3], tone: u8) -> [u8; 3] {
    let base = mark_rgb(theme, tone);
    if contrast(base, card) >= TOAST_TONE_CONTRAST {
        return base;
    }
    let top = base.map(to_linear).into_iter().fold(0.0f32, f32::max);
    let bright = if top > 0.0 {
        base.map(|v| from_linear(to_linear(v) / top))
    } else {
        base
    };
    let mut c = bright;
    let mut t = 0.0;
    while contrast(c, card) < TOAST_TONE_CONTRAST && t < 1.0 {
        t += 0.05;
        c = mix(TOAST_TEXT, bright, t);
    }
    c
}

/// The place and the hint: the text a little toward the card, never so
/// far that it stops being easy to read.
fn toast_dim(card: [u8; 3]) -> [u8; 3] {
    let mut t = 0.7;
    while contrast(mix(TOAST_TEXT, card, t), card) < TOAST_DIM_CONTRAST && t < 1.0 {
        t += 0.05;
    }
    mix(TOAST_TEXT, card, t.min(1.0))
}

/// How the toast card is painted: its rects, and each span kind's text
/// colour (RGBA) and whether it is bold, by `ToastStack::spans` kind.
struct ToastLook {
    rects: Vec<Rect>,
    text: [([u8; 4], bool); 6],
}

/// The toast card at `[x, y, w, h]` px, read like a desktop banner: a
/// solid blue card (`toast_card`) with a hairline frame, the titles
/// white and bold, the body white, the place and the hint dimmer; each
/// toast's tone a stripe down its left edge, and a hairline between two
/// toasts. What the window draws and the headless pictures
/// (`toast_tests::pictures`) draw alike.
fn toast_look(
    theme: &ThemeColors,
    st: &ToastStack,
    [x, y, w, h]: [f32; 4],
    grid_top: f32,
    (cell_w, line_h): (f32, f32),
    scale: f32,
) -> ToastLook {
    let t = scale.max(1.0).round();
    let card = toast_card(theme);
    let edge = mix(TOAST_TEXT, card, 0.3);
    let mut rects = vec![Rect {
        x,
        y,
        w,
        h,
        color: card,
        alpha: 1.0,
    }];
    for (ex, ey, ew, eh) in [
        (x, y, w, t),
        (x, y + h - t, w, t),
        (x, y, t, h),
        (x + w - t, y, t, h),
    ] {
        rects.push(Rect {
            x: ex,
            y: ey,
            w: ew,
            h: eh,
            color: edge,
            ..Default::default()
        });
    }
    for (i, (_, r, tone)) in st.boxes.iter().enumerate() {
        let by = grid_top + r.y as f32 * line_h;
        if i > 0 {
            rects.push(Rect {
                x,
                y: by,
                w,
                h: t,
                color: edge,
                ..Default::default()
            });
        }
        // In the card's left margin, inside its frame and the hairline.
        rects.push(Rect {
            x: x + t,
            y: by + t,
            w: (t * 4.0).min(cell_w * 0.45),
            h: r.h as f32 * line_h - t,
            color: toast_tone(theme, card, tone_index(*tone)),
            ..Default::default()
        });
    }
    let rgba = |c: [u8; 3]| [c[0], c[1], c[2], 0xff];
    let (text, dim) = (rgba(TOAST_TEXT), rgba(toast_dim(card)));
    ToastLook {
        rects,
        text: [
            (text, true),
            (text, true),
            (text, true),
            (dim, false),
            (text, false),
            (dim, false),
        ],
    }
}

fn tone_index(tone: crate::toast::Tone) -> u8 {
    match tone {
        crate::toast::Tone::Done => 0,
        crate::toast::Tone::Failed => 1,
        crate::toast::Tone::Attention => 2,
    }
}

/// Where each toast and the hint line are in the window, in physical
/// px, for the click that lands on one: `(Some(pane), rect)` a toast,
/// `(None, rect)` the hint line.
fn toast_bounds(st: &ToastStack, chrome: &Chrome) -> Vec<(Option<PaneId>, [f32; 4])> {
    let px = |r: ply_mux::Rect| {
        [
            chrome.padding + r.x as f32 * chrome.cell.0,
            chrome.grid_top() + r.y as f32 * chrome.cell.1,
            r.w as f32 * chrome.cell.0,
            r.h as f32 * chrome.cell.1,
        ]
    };
    st.boxes
        .iter()
        .map(|(p, r, _)| (Some(*p), px(*r)))
        .chain(std::iter::once((None, px(st.footer))))
        .collect()
}

/// What a click at `(px, py)` hits among `bounds`; `None` outside them
/// all, where the click is the panes' as ever.
fn hit_toast(bounds: &[(Option<PaneId>, [f32; 4])], px: f32, py: f32) -> Option<ToastHit> {
    bounds
        .iter()
        .find(|(_, [x, y, w, h])| px >= *x && px < x + w && py >= *y && py < y + h)
        .map(|(p, _)| p.map_or(ToastHit::Dismiss, ToastHit::Pane))
}

/// Columns of text the tab sidebar takes: as wide as its longest row,
/// within these, so it fits what it holds without crowding the terminal
/// it floats over.
const SIDEBAR_MIN_COLS: usize = 24;
const SIDEBAR_MAX_COLS: usize = 40;
/// The most of the window's width it takes on a narrow window.
const SIDEBAR_MAX_FRACTION: f32 = 0.4;
/// The accent's share of the highlighted row's fill: enough to find the
/// row, not so much that it shouts over the current tab's accent text.
const SIDEBAR_HIGHLIGHT: f32 = 0.2;

/// Where the tab sidebar goes: a panel floating one cell in from the
/// window's top left corner (under the traffic lights' band), as big as
/// its content, and how much text fits in it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SidebarGeom {
    /// `[x, y, w, h]` of the panel.
    rect: [f32; 4],
    /// Corner radius.
    radius: f32,
    /// Where its text starts.
    text_left: f32,
    text_top: f32,
    cols: usize,
    lines: usize,
}

/// The sidebar's text, one line per row, ready to shape.
#[derive(Debug)]
struct SidebarText {
    text: String,
    /// `(range, kind)`: 0 accent bold, 1 dim, 2 text, 3 session, 4 / 5 /
    /// 6 a ✓ / ✗ / • mark.
    spans: Vec<(std::ops::Range<usize>, u8)>,
    /// The highlighted row's line.
    select_line: Option<usize>,
    /// Where the caret goes: `(line, byte in that line)`, the search
    /// line's end (`usize::MAX`) or the edit field's cursor.
    caret: Option<(usize, usize)>,
}

/// `s` in lines of at most `cols` cells, broken between words (a word
/// longer than a line is cut to fit). The sidebar is narrower than its
/// delete question.
fn wrap_words(s: &str, cols: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let word = truncate_chars(word, cols);
        let have = cur.chars().count();
        if have > 0 && have + 1 + word.chars().count() > cols {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(&word);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

type SidebarLine = Vec<(String, u8)>;

/// The foot's lines at `cols`: the row's name cut to fit, a question
/// wrapped between words, key chips wrapped between chips.
fn sidebar_foot(foot: &[crate::sidebar::FootLine], cols: usize) -> Vec<SidebarLine> {
    use crate::sidebar::FootLine;
    let mut out = Vec::new();
    for line in foot {
        match line {
            FootLine::Text(s) => out.push(vec![(truncate_chars(s, cols).into_owned(), 2)]),
            FootLine::Prompt(s) => {
                out.extend(wrap_words(s, cols).into_iter().map(|l| vec![(l, 0)]))
            }
            FootLine::Keys(chips) => {
                let mut cur: SidebarLine = Vec::new();
                let mut used = 0;
                for (key, what) in chips {
                    let w = key.chars().count() + 1 + what.chars().count();
                    if used > 0 && used + 3 + w > cols {
                        out.push(std::mem::take(&mut cur));
                        used = 0;
                    }
                    if used > 0 {
                        cur.push((" · ".to_string(), 1));
                        used += 3;
                    }
                    cur.push((key.clone(), 0));
                    cur.push((format!(" {what}"), 1));
                    used += w;
                }
                if !cur.is_empty() {
                    out.push(cur);
                }
            }
        }
    }
    out
}

/// A tab's label: its number, and its name when it has one.
fn sidebar_tab_label(tab: usize, name: &str) -> String {
    if name.is_empty() {
        (tab + 1).to_string()
    } else {
        format!("{} {name}", tab + 1)
    }
}

/// Cells before a tab row's label: a space, the current tab's `●`, a
/// space.
const SIDEBAR_GUTTER: usize = 3;

/// Columns a row's marks take after its name: a space, then each part
/// with a space between. 0 for none.
fn sidebar_marks_cols(it: &SidebarItem) -> usize {
    if it.marks.is_empty() {
        return 0;
    }
    it.marks.iter().map(|(s, _)| s.chars().count() + 1).sum()
}

/// Columns a row wants: its name and marks, and its program or "saved"
/// two cells off to the right.
fn sidebar_item_cols(it: &SidebarItem) -> usize {
    let right = |s: &str| {
        if s.is_empty() {
            0
        } else {
            2 + s.chars().count()
        }
    };
    sidebar_marks_cols(it)
        + match it.tab {
            None => it.name.chars().count() + right(if it.running { "" } else { "saved" }),
            Some(t) => {
                SIDEBAR_GUTTER + sidebar_tab_label(t, it.name).chars().count() + right(it.process)
            }
        }
}

/// The text size the sidebar wants: as wide as its longest row (24 to
/// 40 columns), as tall as its title, rows and foot.
fn sidebar_want(sb: &SidebarOverlay) -> (usize, usize) {
    let cols = sb
        .items
        .iter()
        .map(sidebar_item_cols)
        .chain([sb.title.chars().count()])
        .max()
        .unwrap_or(0)
        .clamp(SIDEBAR_MIN_COLS, SIDEBAR_MAX_COLS);
    let head = 2 + usize::from(sb.query.is_some());
    let foot = sidebar_foot(sb.foot, cols).len();
    (
        cols,
        head + sb.items.len().max(1) + usize::from(foot > 0) + foot,
    )
}

/// The edit field's text in `room` cells, scrolled so the cursor (a
/// byte offset) shows: what to draw, and the cursor's byte in it.
fn edit_window(text: &str, cursor: usize, room: usize) -> (String, usize) {
    let chars: Vec<char> = text.chars().collect();
    let at = text[..cursor.min(text.len())].chars().count();
    // The caret after the last char needs a cell of its own.
    let room = room.max(1);
    let start = (at + 1).saturating_sub(room);
    let shown: String = chars.iter().skip(start).take(room).collect();
    let byte = shown
        .char_indices()
        .nth(at - start)
        .map_or(shown.len(), |(i, _)| i);
    (shown, byte)
}

/// One row of the tree at `cols`. A tab: the gutter (`●` on the current
/// tab), its number and name, its mark, and its program right-aligned
/// and dim; the name is cut before the program is. A session: its name,
/// its marks counted, and "saved" at the right when it isn't running.
/// The marks are never cut. An edit field replaces the name.
/// Returns the line and, for an edit field, the cursor's byte in it.
/// A row of another computer's: its host (the session's look, `ssh` dim
/// at the right), one of its sessions (under it, as a tab sits, by name
/// alone), or a host that can't be reached, all dim.
fn remote_sidebar_row(it: &SidebarItem, cols: usize) -> SidebarLine {
    let fit = |s: &str, n: usize| truncate_chars(s, n).into_owned();
    match it.tab {
        Some(_) => {
            let avail = cols.saturating_sub(SIDEBAR_GUTTER);
            vec![
                (" ".to_string(), 1),
                (" ".to_string(), 0),
                (" ".to_string(), 1),
                (fit(it.name, avail), 2),
            ]
        }
        None if !it.running => vec![(fit(it.name, cols), 1)],
        None => {
            let right = "ssh";
            let label = fit(it.name, cols.saturating_sub(right.len() + 1));
            let pad = cols.saturating_sub(label.chars().count() + right.len());
            if pad == 0 {
                return vec![(label, 3)];
            }
            vec![(label, 3), (" ".repeat(pad), 1), (right.to_string(), 1)]
        }
    }
}

fn sidebar_row(it: &SidebarItem, cols: usize) -> (SidebarLine, Option<usize>) {
    if it.remote {
        return (remote_sidebar_row(it, cols), None);
    }
    let fit = |s: &str, n: usize| truncate_chars(s, n).into_owned();
    let bytes = |l: &SidebarLine| l.iter().map(|(s, _)| s.len()).sum::<usize>();
    let mut line: SidebarLine = Vec::new();
    let mut avail = cols;
    if let Some(t) = it.tab {
        let dot = if it.current { "●" } else { " " };
        line.push((" ".to_string(), 1));
        line.push((dot.to_string(), 0));
        line.push((" ".to_string(), 1));
        avail = cols.saturating_sub(SIDEBAR_GUTTER);
        if let Some((text, cursor)) = it.edit {
            let num = format!("{} ", t + 1);
            line.push((num.clone(), 1));
            let (shown, byte) = edit_window(text, cursor, avail.saturating_sub(num.len()));
            let at = bytes(&line) + byte;
            line.push((shown, 2));
            return (line, Some(at));
        }
    } else if let Some((text, cursor)) = it.edit {
        let (shown, byte) = edit_window(text, cursor, cols);
        line.push((shown, 2));
        return (line, Some(byte));
    }
    let (label, right) = match it.tab {
        Some(t) => (sidebar_tab_label(t, it.name), it.process),
        None => (it.name.to_string(), if it.running { "" } else { "saved" }),
    };
    let label_n = label.chars().count();
    let marks_n = sidebar_marks_cols(it);
    let avail = avail.saturating_sub(marks_n);
    // The program keeps what the label doesn't need, down to a cell or
    // two of name; past that the program is cut too, then dropped.
    let keep = label_n.min(match it.tab {
        Some(t) => (t + 1).to_string().len() + 2,
        None => 3,
    });
    let right_room = avail.saturating_sub(keep + 1);
    let right = if right.is_empty() || right_room == 0 {
        String::new()
    } else {
        fit(right, right_room)
    };
    let right_n = right.chars().count();
    let label = fit(
        &label,
        avail.saturating_sub(right_n + usize::from(right_n > 0)),
    );
    match it.tab {
        Some(t) => {
            let num_len = (t + 1).to_string().len().min(label.len());
            let (num, rest) = label.split_at(num_len);
            let (nk, rk) = if it.current { (0, 0) } else { (1, 2) };
            line.push((num.to_string(), nk));
            line.push((rest.to_string(), rk));
        }
        None => line.push((label.clone(), if it.current { 0 } else { 3 })),
    }
    for (part, m) in it.marks {
        line.push((" ".to_string(), 1));
        line.push((part.clone(), mark_kind(*m, 4)));
    }
    if right_n > 0 {
        let pad = avail.saturating_sub(label.chars().count() + right_n);
        line.push((" ".repeat(pad), 1));
        line.push((right, 1));
    }
    (line, None)
}

/// Lay the sidebar out in `cols` × `lines`: the title (and the search
/// line while searching), the tree scrolled to keep the highlight in
/// view, and the foot pinned to the bottom. A short window keeps three
/// rows of tree and lets the foot go first.
fn compose_sidebar(sb: &SidebarOverlay, cols: usize, lines: usize) -> SidebarText {
    let fit = |s: &str, n: usize| truncate_chars(s, n).into_owned();
    let mut ls: Vec<SidebarLine> = Vec::new();
    let mut caret = None;
    let mut select_line = None;
    let foot_lines = sidebar_foot(sb.foot, cols);
    if cols > 0 && lines > 0 {
        ls.push(vec![(fit(sb.title, cols), 0)]);
        if let Some(q) = sb.query {
            // The end of a long query stays in view, where you type.
            let room = cols.saturating_sub(2);
            let n = q.chars().count();
            let tail: String = q.chars().skip(n.saturating_sub(room)).collect();
            caret = Some((ls.len(), usize::MAX));
            ls.push(vec![("/".to_string(), 0), (tail, 2)]);
        }
        ls.push(Vec::new());
        let room = lines.saturating_sub(ls.len());
        let foot = foot_lines.len().min(room.saturating_sub(room.min(3) + 1));
        let cap = room - foot - usize::from(foot > 0);
        if sb.items.is_empty() {
            if cap > 0 {
                let empty = if sb.query.is_some() {
                    "no matches"
                } else {
                    "no sessions"
                };
                ls.push(vec![(fit(empty, cols), 1)]);
            }
        } else {
            let start = crate::sidebar::scroll_start(sb.items.len(), sb.selected, cap);
            for (i, it) in sb.items.iter().enumerate().skip(start).take(cap) {
                if i == sb.selected {
                    select_line = Some(ls.len());
                }
                let (line, cursor) = sidebar_row(it, cols);
                if let Some(b) = cursor {
                    caret = Some((ls.len(), b));
                }
                ls.push(line);
            }
        }
        while ls.len() + foot < lines {
            ls.push(Vec::new());
        }
        ls.extend(foot_lines.into_iter().take(foot));
        ls.truncate(lines);
    }
    // One span per segment and per line break: glyphon drops bytes no
    // span covers.
    let mut text = String::new();
    let mut spans = Vec::new();
    for (i, line) in ls.iter().enumerate() {
        if i > 0 {
            text.push('\n');
            spans.push((text.len() - 1..text.len(), 1));
        }
        for (seg, kind) in line.iter().filter(|(seg, _)| !seg.is_empty()) {
            let start = text.len();
            text.push_str(seg);
            spans.push((start..text.len(), *kind));
        }
    }
    SidebarText {
        text,
        spans,
        select_line,
        caret,
    }
}

/// The help card's text for one frame, and where its pieces landed: what
/// the renderer shapes, and what it lays its rects (selection bars) by.
#[derive(Debug)]
struct HelpText {
    text: String,
    /// `(range, style)`: 0 accent bold (title, chord), 2 text, 3 dim, 4
    /// text bold (the query), 5 a fuzzy hit, 6 the selected category.
    spans: Vec<(std::ops::Range<usize>, u8)>,
    /// The category column's width, and where the body column starts.
    side_cols: usize,
    body_left_col: usize,
    body_cols: usize,
    /// First body line shown, and the most it can be.
    scroll: usize,
    max_scroll: usize,
    /// Body lines `[start, end)` of the expanded hit while searching.
    sel_lines: (usize, usize),
}

/// Push `s` styled, with the chars at `hl` in the match style.
fn push_hl(row: &mut Vec<(String, u8)>, s: &str, style: u8, hl: &[usize]) {
    if hl.is_empty() {
        row.push((s.to_string(), style));
        return;
    }
    let mut cur = String::new();
    let mut cur_style = style;
    for (i, ch) in s.chars().enumerate() {
        let st = if hl.binary_search(&i).is_ok() {
            5
        } else {
            style
        };
        if st != cur_style && !cur.is_empty() {
            row.push((std::mem::take(&mut cur), cur_style));
        }
        cur_style = st;
        cur.push(ch);
    }
    if !cur.is_empty() {
        row.push((cur, cur_style));
    }
}

/// Word-wrap by cell count (monospace: one char ≈ one cell). Returns
/// (line, char offset of the line's start in `s`).
fn wrap_cols(s: &str, cols: usize) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0usize;
    let mut cur_start = 0usize;
    let mut pos = 0usize;
    for word in s.split(' ') {
        let wl = word.chars().count();
        if cur_len > 0 && cur_len + 1 + wl > cols {
            out.push((std::mem::take(&mut cur), cur_start));
            cur_len = 0;
            cur_start = pos;
        }
        if cur_len > 0 {
            cur.push(' ');
            cur_len += 1;
        }
        cur.push_str(word);
        cur_len += wl;
        pos += wl + 1;
    }
    if !cur.is_empty() || out.is_empty() {
        out.push((cur, cur_start));
    }
    out
}

/// A key column entry in lines of at most `cols` cells, broken after a
/// `, ` or a `|` (`cmd+h/j/k/l,` / `cmd+shift+left/down/up/right`); a
/// piece longer than a line is clipped.
fn wrap_keys(s: &str, cols: usize) -> Vec<String> {
    let mut pieces: Vec<&str> = Vec::new();
    let mut start = 0;
    for (i, c) in s.char_indices() {
        let end = i + c.len_utf8();
        if c == '|' || (c == ' ' && s[..i].ends_with(',')) {
            pieces.push(&s[start..end]);
            start = end;
        }
    }
    pieces.push(&s[start..]);
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for p in pieces {
        if !cur.is_empty() && cur.trim_end().chars().count() + p.trim_end().chars().count() > cols {
            out.push(clip_cols(cur.trim_end(), cols));
            cur.clear();
        }
        cur.push_str(p);
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(clip_cols(cur.trim_end(), cols));
    }
    out
}

/// Truncate `s` to `cols` cells with a trailing ellipsis.
fn clip_cols(s: &str, cols: usize) -> String {
    if s.chars().count() <= cols {
        s.to_string()
    } else {
        s.chars()
            .take(cols.saturating_sub(1))
            .chain(std::iter::once('…'))
            .collect()
    }
}

/// Lay the help card out in `inner_cols` × (`body_rows` + 5): the title
/// and entry count, the search field, then the category column beside the
/// body (the selected category's rows, or the ranked hits with the
/// selected one expanded), then the footer. `search_scroll` is last
/// frame's scroll while searching, which follows the cursor from there.
fn compose_help(
    h: &HelpOverlay,
    inner_cols: usize,
    body_rows: usize,
    search_scroll: usize,
) -> HelpText {
    let searching = !h.query.is_empty();
    let indent = |c: &HelpCategory| if c.nested { 2 } else { 0 };
    // Category column: wide enough for the longest title plus a count.
    let side_cols = h
        .categories
        .iter()
        .map(|c| indent(c) + c.title.chars().count() + 7)
        .max()
        .unwrap_or(12)
        .clamp(12, (inner_cols / 3).max(12));
    // " │ " divider between the category column and the body.
    let body_left_col = side_cols + 3;
    let body_cols = inner_cols.saturating_sub(body_left_col).max(20);

    // ---- Body rows as styled spans (body column only).
    let mut rows: Vec<Vec<(String, u8)>> = Vec::new();
    if h.rows.is_empty() {
        let msg = if searching {
            format!("no matches for “{}”", h.query)
        } else {
            "nothing in this category".to_string()
        };
        rows.push(vec![(msg, 3)]);
    }
    // Line range [start, end) of the expanded hit, for the highlight bar
    // and scroll-follow.
    let mut sel_lines: (usize, usize) = (0, 0);
    if searching {
        // fzf-style: one line per hit — chord, two spaces, description —
        // clipped to the row, no column alignment (a long chord would
        // otherwise push every description off the right edge). The
        // category sits in a fixed-width dim column on the right so tags
        // line up.
        let tag_cols = h
            .categories
            .iter()
            .map(|c| c.title.chars().count())
            .max()
            .unwrap_or(0)
            .min(body_cols / 3);
        let text_cols = body_cols.saturating_sub(tag_cols + 2).max(10);
        let cursor = h.cursor.min(h.rows.len().saturating_sub(1));
        for (i, r) in h.rows.iter().enumerate() {
            let tag = clip_cols(r.category.unwrap_or(""), tag_cols);
            if i == cursor {
                // Expanded: "▸ chord" on the first line, then the full
                // description word-wrapped underneath.
                sel_lines.0 = rows.len();
                let mut row: Vec<(String, u8)> = Vec::new();
                row.push(("▸ ".to_string(), 0));
                let key = clip_cols(r.key, text_cols.saturating_sub(2));
                push_hl(&mut row, &key, 0, r.key_hl);
                let used = 2 + key.chars().count();
                let gap = body_cols.saturating_sub(used + tag.chars().count()).max(2);
                row.push((" ".repeat(gap), 3));
                row.push((tag, 3));
                rows.push(row);
                for (l, off) in wrap_cols(r.desc, text_cols.saturating_sub(2)) {
                    let mut row: Vec<(String, u8)> = Vec::new();
                    row.push(("  ".to_string(), 3));
                    let hl: Vec<usize> = r
                        .desc_hl
                        .iter()
                        .filter_map(|&i| i.checked_sub(off))
                        .filter(|&i| i < l.chars().count())
                        .collect();
                    push_hl(&mut row, &l, 2, &hl);
                    rows.push(row);
                }
                sel_lines.1 = rows.len();
                continue;
            }
            let mut row: Vec<(String, u8)> = Vec::new();
            row.push(("  ".to_string(), 3));
            let key = clip_cols(r.key, text_cols.saturating_sub(2));
            let key_len = key.chars().count();
            push_hl(&mut row, &key, 0, r.key_hl);
            let rest = text_cols.saturating_sub(key_len + 4);
            let mut used = 2 + key_len;
            if rest >= 4 {
                let desc = clip_cols(r.desc, rest);
                row.push(("  ".to_string(), 3));
                push_hl(&mut row, &desc, 2, r.desc_hl);
                used += 2 + desc.chars().count();
            }
            let gap = body_cols.saturating_sub(used + tag.chars().count()).max(2);
            row.push((" ".repeat(gap), 3));
            row.push((tag, 3));
            rows.push(row);
        }
    } else {
        // Browse: two aligned columns, each wrapped in its own column (a
        // long chord list breaks between its chords).
        let key_cols = h
            .rows
            .iter()
            .map(|r| r.key.chars().count())
            .max()
            .unwrap_or(0)
            .min(body_cols / 2);
        let desc_cols = body_cols.saturating_sub(key_cols + 2).max(10);
        for r in h.rows {
            let keys = wrap_keys(r.key, key_cols);
            let lines = wrap_cols(r.desc, desc_cols);
            for i in 0..keys.len().max(lines.len()) {
                let key = keys.get(i).map_or("", String::as_str);
                let pad = key_cols.saturating_sub(key.chars().count());
                let desc = lines.get(i).map_or(String::new(), |(l, _)| l.clone());
                rows.push(vec![
                    (key.to_string(), 0),
                    (" ".repeat(pad + 2), 3),
                    (desc, 2),
                ]);
            }
        }
    }

    // Clamp the scroll against what fits. While searching the scroll
    // follows the cursor instead of the app's value.
    let max_scroll = rows.len().saturating_sub(body_rows);
    let scroll = if searching {
        let mut sc = search_scroll;
        if sel_lines.0 < sc {
            sc = sel_lines.0;
        } else if sel_lines.1 > sc + body_rows {
            sc = sel_lines.1.saturating_sub(body_rows);
        }
        sc.min(max_scroll)
    } else {
        h.scroll.min(max_scroll)
    };

    // ---- Text.
    let pad_between =
        |left: usize, right: usize| " ".repeat(inner_cols.saturating_sub(left + right).max(1));
    let mut text = String::new();
    let mut spans: Vec<(std::ops::Range<usize>, u8)> = Vec::new();
    let mut push = |s: &str, kind: u8| push_span(s, kind, &mut text, &mut spans);

    // Row 0: title, entry count on the right.
    let title = "plyterm help";
    let count = format!("{} entries", h.total);
    push(title, 0);
    push(
        &pad_between(title.chars().count(), count.chars().count()),
        3,
    );
    push(&count, 3);
    push("\n", 3);
    // Row 1: search input with a cursor; hit count on the right while a
    // query is active.
    let prompt = " ▸ ";
    push(prompt, 0);
    let shown: usize = h.categories.iter().map(|c| c.count).sum();
    let right = if searching {
        format!("{shown}/{} ", h.total)
    } else {
        String::new()
    };
    let left_len = if searching {
        push(h.query, 4);
        push("▏", 0);
        prompt.chars().count() + h.query.chars().count() + 1
    } else {
        let placeholder = "type to search (fuzzy, fzf-style)";
        push(placeholder, 3);
        prompt.chars().count() + placeholder.chars().count()
    };
    push(&pad_between(left_len, right.chars().count()), 3);
    push(&right, 3);
    push("\n", 3);
    push("\n", 3);
    // Body: category cell | divider | body row, for each body row.
    for i in 0..body_rows {
        let mut used = 0usize;
        if let Some(c) = h.categories.get(i) {
            let sel = !searching && i == h.selected;
            let pad = indent(c);
            let title_max = side_cols.saturating_sub(6 + pad);
            let t = clip_cols(c.title, title_max);
            let n = format!("{}", c.count);
            let gap = side_cols.saturating_sub(1 + pad + t.chars().count() + n.chars().count());
            let style = if sel {
                6
            } else if searching && c.count == 0 {
                3
            } else {
                2
            };
            push(&" ".repeat(1 + pad), style);
            push(&t, style);
            push(&" ".repeat(gap), style);
            push(&n, if sel { 6 } else { 3 });
            used = side_cols;
        }
        push(&" ".repeat(side_cols.saturating_sub(used)), 3);
        push(" │ ", 3);
        if let Some(row) = rows.get(scroll + i) {
            for (s, kind) in row {
                push(s, *kind);
            }
        }
        push("\n", 3);
    }
    push("\n", 3);
    // Footer: key hints left, scroll position right. Esc clears a query
    // before it closes.
    let hints = if searching {
        "↑↓ PgUp PgDn move · Backspace edit · Esc clear"
    } else {
        "↑↓ ←→ Tab category · PgUp PgDn scroll · type to search · Esc close"
    };
    let pos = if max_scroll > 0 {
        format!("{}–{} of {}", scroll + 1, scroll + body_rows, rows.len())
    } else {
        String::new()
    };
    push(hints, 3);
    push(&pad_between(hints.chars().count(), pos.chars().count()), 3);
    push(&pos, 3);
    HelpText {
        text,
        spans,
        side_cols,
        body_left_col,
        body_cols,
        scroll,
        max_scroll,
        sel_lines,
    }
}

/// The highlighted row's fill: the accent mixed a fifth into the panel's
/// own colour, under the row's normal text.
fn sidebar_highlight(theme: &ThemeColors) -> [u8; 3] {
    mix(theme.border_active, theme.bg, SIDEBAR_HIGHLIGHT)
}

/// The rows of a rounded rect `[x, y, w, h]` with corner radius `r`, as
/// `(top, height, inset)` bands: one pixel row each through the corners,
/// one band for the straight middle. The quad pipeline has no corner
/// radius; a stack of rects is how the corners get drawn.
fn rounded_bands(rect: [f32; 4], r: f32) -> Vec<(f32, f32, f32)> {
    let [_, y, _, h] = rect;
    let r = r.min(h / 2.0).max(0.0).floor();
    let inset = |j: f32| {
        let d = r - j - 0.5;
        (r - (r * r - d * d).max(0.0).sqrt()).round()
    };
    let mut out = Vec::new();
    let n = r as usize;
    for j in 0..n {
        out.push((y + j as f32, 1.0, inset(j as f32)));
    }
    if h > 2.0 * r {
        out.push((y + r, h - 2.0 * r, 0.0));
    }
    for j in (0..n).rev() {
        out.push((y + h - 1.0 - j as f32, 1.0, inset(j as f32)));
    }
    out
}

/// The sidebar's panel: its fill, the terminal's own background at the
/// window's opacity (the same glass as the terminal beside it), and a
/// `t`-thick hairline round the rounded edge.
fn sidebar_panel(g: &SidebarGeom, t: f32, theme: &ThemeColors) -> Vec<Rect> {
    let [x, y, w, h] = g.rect;
    let mut out = Vec::new();
    for (by, bh, inset) in rounded_bands(g.rect, g.radius) {
        out.push(Rect {
            x: x + inset,
            y: by,
            w: (w - 2.0 * inset).max(0.0),
            h: bh,
            color: theme.bg,
            alpha: theme.bg_opacity,
        });
    }
    // The hairline is the outer shape less the inner one, a `t` in.
    let inner = [x + t, y + t, (w - 2.0 * t).max(0.0), (h - 2.0 * t).max(0.0)];
    let inner_bands = rounded_bands(inner, (g.radius - t).max(0.0));
    let inner_at = |py: f32| {
        inner_bands
            .iter()
            .find(|(by, bh, _)| py >= *by && py < by + bh)
            .map(|b| b.2)
    };
    let edge = |x: f32, y: f32, w: f32, h: f32| Rect {
        x,
        y,
        w,
        h,
        color: theme.border_inactive,
        ..Default::default()
    };
    for (by, bh, inset) in rounded_bands(g.rect, g.radius) {
        let (l, r) = (x + inset, x + w - inset);
        if bh > 1.0 {
            // The straight sides.
            out.push(edge(l, by, t, bh));
            out.push(edge(r - t, by, t, bh));
            continue;
        }
        match inner_at(by) {
            None => out.push(edge(l, by, r - l, 1.0)),
            Some(i) => {
                let (il, ir) = (inner[0] + i, inner[0] + inner[2] - i);
                out.push(edge(l, by, (il - l).max(t), 1.0));
                out.push(edge((ir).min(r - t), by, (r - ir).max(t), 1.0));
            }
        }
    }
    out
}

/// The window's own background, everywhere but under the sidebar's
/// panel: the panel is the same glass, and the two layered would add up
/// to a near-opaque panel. Drawn first, over a transparent clear.
fn window_bg_around(win: (f32, f32), g: &SidebarGeom, theme: &ThemeColors) -> Vec<Rect> {
    let [x, y, w, h] = g.rect;
    let (ww, wh) = win;
    let bg = |x: f32, y: f32, w: f32, h: f32| Rect {
        x,
        y,
        w,
        h,
        color: theme.bg,
        alpha: theme.bg_opacity,
    };
    let mut out = vec![
        bg(0.0, 0.0, ww, y),
        bg(0.0, y + h, ww, (wh - y - h).max(0.0)),
    ];
    for (by, bh, inset) in rounded_bands(g.rect, g.radius) {
        out.push(bg(0.0, by, x + inset, bh));
        let r = x + w - inset;
        out.push(bg(r, by, (ww - r).max(0.0), bh));
    }
    out.retain(|r| r.w > 0.0 && r.h > 0.0);
    out
}

/// The stretches of `[0, right)` a grid row spanning `top..bottom` may
/// draw text in once the popup holes it crosses are cut out, left to
/// right. Glyphs render after every quad, so a card can't simply cover
/// the rows under it; cutting the row's bounds is what keeps them off.
/// Four holes at most: the tab sidebar, the popup card, the badge and
/// the toasts.
fn row_gaps(holes: &[[f32; 4]], top: f32, bottom: f32, right: i32) -> ([(i32, i32); 5], usize) {
    let mut cuts = [(0i32, 0i32); 4];
    let mut n = 0;
    for h in holes.iter().take(4) {
        if h[1] < bottom && h[1] + h[3] > top {
            cuts[n] = (h[0].floor() as i32, (h[0] + h[2]).ceil() as i32);
            n += 1;
        }
    }
    cuts[..n].sort_unstable();
    let mut out = [(0i32, 0i32); 5];
    let mut m = 0;
    let mut x = 0;
    for c in &cuts[..n] {
        if c.0 > x {
            out[m] = (x, c.0);
            m += 1;
        }
        x = x.max(c.1);
    }
    if x < right {
        out[m] = (x, right);
        m += 1;
    }
    (out, m)
}

fn overlaps(a: [f32; 4], x: f32, y: f32, w: f32, h: f32) -> bool {
    x < a[0] + a[2] && x + w > a[0] && y < a[1] + a[3] && y + h > a[1]
}

/// Where the chrome sits in a window, in physical px: the tab strip
/// (top, bottom or none), the band the traffic lights need, and the grid
/// between them. Plain numbers, so the geometry every offset, hit-test
/// and grid size reads from is testable without a GPU.
#[derive(Debug, Clone, Copy)]
struct Chrome {
    width: f32,
    height: f32,
    /// Side padding: left of the grid and right of it.
    padding: f32,
    /// Above and below the grid. The bottom also gets whatever is left
    /// under the last whole row, always less than a row.
    padding_y: f32,
    /// Cell width, line height.
    cell: (f32, f32),
    /// Height of the native title bar the traffic lights float in; 0
    /// when they don't share our canvas.
    lights: f32,
    tab_bar: TabBar,
    /// Height of the locked-sessions band under the strip (or under the
    /// lights' band); 0 when there is none.
    banner: f32,
}

impl Chrome {
    /// The strip's height. At the top it shares the title bar with the
    /// traffic lights, so it is at least as tall as that bar.
    fn strip_h(&self) -> f32 {
        let row = self.cell.1 + self.padding;
        match self.tab_bar {
            TabBar::Hidden | TabBar::Sidebar => 0.0,
            TabBar::Top => row.max(self.lights),
            TabBar::Bottom => row,
        }
    }

    /// Top edge of the strip, `None` when there is none.
    fn strip_y(&self) -> Option<f32> {
        match self.tab_bar {
            TabBar::Hidden | TabBar::Sidebar => None,
            TabBar::Top => Some(0.0),
            TabBar::Bottom => Some(self.height - self.strip_h()),
        }
    }

    /// The top strip, or else the traffic lights' band: the chrome at the
    /// window's top edge, above the banner.
    fn top_band(&self) -> f32 {
        match self.tab_bar {
            TabBar::Top => self.strip_h(),
            _ => self.lights,
        }
    }

    /// Kept clear above the grid's padding: the top band, so the grid
    /// never sits under the lights, and the banner under it.
    fn top_reserve(&self) -> f32 {
        self.top_band() + self.banner
    }

    /// Where the banner goes, `[x, y, w, h]`: full width, right under
    /// the top band. `None` when there is none.
    fn banner_rect(&self) -> Option<[f32; 4]> {
        (self.banner > 0.0).then(|| [0.0, self.top_band(), self.width, self.banner])
    }

    /// Kept clear below the grid's padding: the bottom strip.
    fn bottom_reserve(&self) -> f32 {
        match self.tab_bar {
            TabBar::Bottom => self.strip_h(),
            _ => 0.0,
        }
    }

    fn grid_top(&self) -> f32 {
        self.padding_y + self.top_reserve()
    }

    fn cells_in(&self, width: u32, height: u32) -> (u16, u16) {
        let chrome = (
            self.padding * 2.0,
            self.padding_y * 2.0 + self.top_reserve() + self.bottom_reserve(),
        );
        cells_in(width, height, chrome, self.cell)
    }

    fn grid_size(&self) -> (u16, u16) {
        let (cols, rows) = self.cells_in(self.width as u32, self.height as u32);
        (cols.max(1), rows.max(1))
    }

    fn cell_at(&self, px: f32, py: f32) -> (u16, u16) {
        let (cols, rows) = self.grid_size();
        let col = (((px - self.padding) / self.cell.0).floor().max(0.0) as u16)
            .min(cols.saturating_sub(1));
        let row = (((py - self.grid_top()) / self.cell.1).floor().max(0.0) as u16)
            .min(rows.saturating_sub(1));
        (col, row)
    }

    /// The tab sidebar's panel and its text area, for `want_cols` ×
    /// `want_lines` of text (`sidebar_want`): one cell in from the top
    /// left (below the lights' band), as big as that, and no bigger than
    /// what is left of the window, where the list scrolls. On a narrow
    /// window it takes a share of the width, not its columns.
    fn sidebar(&self, want_cols: usize, want_lines: usize) -> SidebarGeom {
        let inset = self.cell.0;
        let margin = self.cell.0;
        let pad = (self.cell.1 * 0.5).round();
        let (x, y) = (inset, self.top_reserve() + inset);
        let max_w = (self.width * SIDEBAR_MAX_FRACTION).min(self.width - inset * 2.0);
        let max_cols = ((max_w - margin * 2.0) / self.cell.0).floor().max(0.0) as usize;
        let cols = want_cols.min(max_cols);
        let max_h = (self.height - y - inset - self.bottom_reserve()).max(0.0);
        let max_lines = ((max_h - pad * 2.0) / self.cell.1).floor().max(0.0) as usize;
        let lines = want_lines.min(max_lines);
        let w = if cols == 0 {
            0.0
        } else {
            cols as f32 * self.cell.0 + margin * 2.0
        };
        let h = if lines == 0 {
            0.0
        } else {
            lines as f32 * self.cell.1 + pad * 2.0
        };
        SidebarGeom {
            rect: [x, y, w, h],
            radius: pad.min(w / 2.0),
            text_left: x + margin,
            text_top: y + pad,
            cols,
            lines,
        }
    }

    /// Chrome a press drags the window by: the strip and the lights' band
    /// (not the banner under them, which is text to read).
    fn drags(&self, py: f32) -> bool {
        py < self.top_band()
            || (self.tab_bar == TabBar::Bottom && py >= self.height - self.strip_h())
    }
}

/// A float's border: four `t`-thick edges just outside its cell rect
/// `[x, y, w, h]` (top, bottom, left, right), kept inside the window. A
/// float on the window's edge with no top / bottom padding has its
/// outside off screen; that edge is drawn on the float's own first (or
/// last) pixel row or column instead. Tiled panes don't use this: two
/// neighbours' frames ran side by side into one doubled line, see
/// `pane_dividers`.
fn pane_border(cell_rect: [f32; 4], t: f32, win: (f32, f32)) -> [[f32; 4]; 4] {
    let [x, y, w, h] = cell_rect;
    let x0 = (x - t).max(0.0);
    let y0 = (y - t).max(0.0);
    let x1 = (x + w + t).min(win.0);
    let y1 = (y + h + t).min(win.1);
    let (bw, bh) = ((x1 - x0).max(0.0), (y1 - y0).max(0.0));
    [
        [x0, y0, bw, t],
        [x0, y1 - t, bw, t],
        [x0, y0, t, bh],
        [x1 - t, y0, t, bh],
    ]
}

/// Which colour a line between panes takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneEdge {
    /// The accent: it touches the pane with the keyboard, in a focused
    /// window.
    Active,
    /// The muted line everywhere else.
    Inactive,
}

/// One `[x, y, w, h]` rect of the lines between tiled panes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Stroke {
    rect: [f32; 4],
    edge: PaneEdge,
}

/// The focus brackets of `pane_dividers`: `len` px long, and none along
/// a `ruled` edge of the area (top, bottom): one a tab strip's hairline
/// already runs along, where an accent bracket would lie right beside it.
#[derive(Debug, Clone, Copy)]
struct Brackets {
    len: f32,
    ruled: [bool; 2],
}

/// The lines between tiled panes: one `t`-thick divider on each shared
/// edge, centred on it, on whole pixels. `panes` are the tiled slots in
/// px (a stack's slot includes its title bars), `focused` the one with
/// the keyboard when the window has focus, `area` the part of the
/// window the grid owns (the window less the tab strip and banner).
///
/// Panes tile with no gap, so a frame round each pane put two lines side
/// by side on every shared edge (a 2`t` band, the accent on the wrong
/// pane's side of it) and a third line a padding's width inside the
/// window's edge, next to the window manager's own: the doubled look.
/// Here the window's edge is the only line there, and a divider meeting
/// it runs on to it through the padding.
///
/// The focused pane colours the divider along its own sides with the
/// accent, exactly as far as each side goes, drawn over the muted rest.
/// Two panes sharing one divider would light it alike, so where a
/// focused side meets the window's edge an accent bracket (`Brackets`)
/// runs from the divider's end along that edge, into the focused pane:
/// it says which side the focus is on without a second line beside the
/// first. A lone pane has nothing to divide, and gets nothing.
fn pane_dividers(
    panes: &[[f32; 4]],
    focused: Option<usize>,
    area: [f32; 4],
    t: f32,
    brackets: Brackets,
) -> Vec<Stroke> {
    const EPS: f32 = 0.5;
    if panes.len() < 2 {
        return Vec::new();
    }
    let near = |a: f32, b: f32| (a - b).abs() < EPS;
    let [left, top, gw, gh] = bounding(panes);
    let (right, bottom) = (left + gw, top + gh);
    let [ax, ay, aw, ah] = area;
    let (ax0, ay0, ax1, ay1) = (ax.round(), ay.round(), (ax + aw).round(), (ay + ah).round());
    // Where a `t` line centred on the pane boundary `v` starts.
    let snap = |v: f32| (v - t / 2.0).round();
    // A divider from boundary `lo` to `hi` along one axis: from the
    // dividers it meets (covering the joint), or from the area's edge
    // where it reaches the grid's.
    let span = |lo: f32, hi: f32, min: f32, max: f32, edge0: f32, edge1: f32| {
        let s = if near(lo, min) { edge0 } else { snap(lo) };
        let e = if near(hi, max) { edge1 } else { snap(hi) + t };
        (s, (e - s).max(0.0))
    };
    let mut out = Vec::new();
    for (i, a) in panes.iter().enumerate() {
        for (j, b) in panes.iter().enumerate() {
            let edge = if focused == Some(i) || focused == Some(j) {
                PaneEdge::Active
            } else {
                PaneEdge::Inactive
            };
            // `a` left of `b`: a vertical divider where their rows meet.
            if near(a[0] + a[2], b[0]) {
                let (lo, hi) = (a[1].max(b[1]), (a[1] + a[3]).min(b[1] + b[3]));
                if hi - lo >= EPS {
                    let (y, h) = span(lo, hi, top, bottom, ay0, ay1);
                    out.push(Stroke {
                        rect: [snap(b[0]), y, t, h],
                        edge,
                    });
                }
            }
            // `a` above `b`: a horizontal one where their columns meet.
            if near(a[1] + a[3], b[1]) {
                let (lo, hi) = (a[0].max(b[0]), (a[0] + a[2]).min(b[0] + b[2]));
                if hi - lo >= EPS {
                    let (x, w) = span(lo, hi, left, right, ax0, ax1);
                    out.push(Stroke {
                        rect: [x, snap(b[1]), w, t],
                        edge,
                    });
                }
            }
        }
    }
    if let Some(f) = focused.and_then(|i| panes.get(i)) {
        let [x, y, w, h] = *f;
        let (on_l, on_t) = (near(x, left), near(y, top));
        let (on_r, on_b) = (near(x + w, right), near(y + h, bottom));
        // A side on the window's edge gets a bracket at each end where it
        // meets a divider, along the edge, as long as `tick` or half the
        // side, whichever is shorter.
        let along = |lo: f32, hi: f32, lo_div: bool, hi_div: bool, len: f32| {
            let mut v = Vec::new();
            let len = len.min(((hi - lo) / 2.0).floor()).max(0.0);
            if lo_div {
                v.push((snap(lo), len));
            }
            if hi_div {
                v.push((snap(hi) + t - len, len));
            }
            v
        };
        let mut ticks = Vec::new();
        let tick = brackets.len;
        let [ruled_t, ruled_b] = brackets.ruled;
        if on_t && !ruled_t {
            for (s, l) in along(x, x + w, !on_l, !on_r, tick) {
                ticks.push([s, ay0, l, t]);
            }
        }
        if on_b && !ruled_b {
            for (s, l) in along(x, x + w, !on_l, !on_r, tick) {
                ticks.push([s, ay1 - t, l, t]);
            }
        }
        if on_l {
            for (s, l) in along(y, y + h, !on_t, !on_b, tick) {
                ticks.push([ax0, s, t, l]);
            }
        }
        if on_r {
            for (s, l) in along(y, y + h, !on_t, !on_b, tick) {
                ticks.push([ax1 - t, s, t, l]);
            }
        }
        out.extend(
            ticks
                .into_iter()
                .filter(|r| r[2] > 0.0 && r[3] > 0.0)
                .map(|rect| Stroke {
                    rect,
                    edge: PaneEdge::Active,
                }),
        );
    }
    // Muted first, so the accent lies on top where they cross.
    out.sort_by_key(|s| s.edge == PaneEdge::Active);
    out
}

/// How far a pane's edge columns' background runs on past its left and
/// right side: to the window's edge for a tiled pane on the grid's edge,
/// through the side padding, so a program that paints its own
/// background (an editor's theme) fills the window edge to edge instead
/// of leaving a strip of the window's translucent background down each
/// side that reads as a border. Floats and inner sides keep to the pane.
fn edge_bleed(slot: [f32; 4], tiled: [f32; 4], win_w: f32) -> [f32; 2] {
    if tiled[2] <= 0.0 {
        return [0.0; 2];
    }
    let near = |a: f32, b: f32| (a - b).abs() < 0.5;
    let [x, _, w, _] = slot;
    let [gx, _, gw, _] = tiled;
    [
        if near(x, gx) { x.max(0.0) } else { 0.0 },
        if near(x + w, gx + gw) {
            (win_w - (x + w)).max(0.0)
        } else {
            0.0
        },
    ]
}

#[cfg(test)]
#[path = "render_dividers_tests.rs"]
mod dividers_tests;

#[cfg(test)]
#[path = "render_marks_tests.rs"]
mod marks_tests;

#[cfg(test)]
#[path = "render_fallback_pictures.rs"]
mod fallback_pictures;
#[cfg(test)]
#[path = "render_memory_tests.rs"]
mod memory_tests;
#[cfg(test)]
#[path = "render_peek_tests.rs"]
mod peek_tests;
#[cfg(test)]
#[path = "render_toast_tests.rs"]
mod toast_tests;

/// The smallest `[x, y, w, h]` holding every rect; all zero for none.
fn bounding(rects: &[[f32; 4]]) -> [f32; 4] {
    let Some(first) = rects.first() else {
        return [0.0; 4];
    };
    let (mut x0, mut y0) = (first[0], first[1]);
    let (mut x1, mut y1) = (first[0] + first[2], first[1] + first[3]);
    for r in rects {
        x0 = x0.min(r[0]);
        y0 = y0.min(r[1]);
        x1 = x1.max(r[0] + r[2]);
        y1 = y1.max(r[1] + r[3]);
    }
    [x0, y0, x1 - x0, y1 - y0]
}

/// The bell's visual flash: four `t`-thick bars on the window's own
/// edges (top, bottom, left, right), whatever the panes inside draw.
fn bell_flash_border(win: (f32, f32), t: f32) -> [[f32; 4]; 4] {
    let (w, h) = win;
    [
        [0.0, 0.0, w, t],
        [0.0, h - t, w, t],
        [0.0, 0.0, t, h],
        [w - t, 0.0, t, h],
    ]
}

/// The tab whose rectangle holds `(px, py)`.
fn hit_tab(bounds: &[(String, [f32; 4])], px: f32, py: f32) -> Option<&str> {
    bounds
        .iter()
        .find(|(_, [x, y, w, h])| px >= *x && px < *x + *w && py >= *y && py < *y + *h)
        .map(|(name, _)| name.as_str())
}

fn strip_row(strip_h: f32, row_h: f32) -> (f32, f32) {
    let row_h = row_h.min(strip_h);
    (row_h, ((strip_h - row_h) * 0.5).floor())
}

/// Whole cells in a `width` × `height` px window once `chrome` (padding,
/// title strip) is taken off. Zero when not even one fits.
fn cells_in(width: u32, height: u32, chrome: (f32, f32), cell: (f32, f32)) -> (u16, u16) {
    let cols = ((width as f32 - chrome.0) / cell.0).floor().max(0.0) as u16;
    let rows = ((height as f32 - chrome.1) / cell.1).floor().max(0.0) as u16;
    (cols, rows)
}

/// The smallest grid a window resize is passed on to the shells at.
/// Below it the window isn't a terminal but a transient sliver — a
/// display going away on lock or sleep reports zero or a few pixels
/// before the real size returns — and resizing to it destroys the
/// scrollback: reflowing to a column or two wraps every line into
/// dozens of rows, the history cap evicts most of them, and when the
/// real size comes back too little is left to fill the screen.
const MIN_GRID: (u16, u16) = (20, 4);

fn usable_grid((cols, rows): (u16, u16)) -> Option<(u16, u16)> {
    (cols >= MIN_GRID.0 && rows >= MIN_GRID.1).then_some((cols, rows))
}

#[cfg(test)]
mod grid_tests {
    use super::{cells_in, usable_grid};

    const CHROME: (f32, f32) = (8.0, 34.0);
    const CELL: (f32, f32) = (8.4, 18.0);

    #[test]
    fn a_sliver_of_a_window_is_not_a_grid() {
        let grid = |w, h| usable_grid(cells_in(w, h, CHROME, CELL));
        assert_eq!(grid(1728, 1117), Some((204, 60)));
        // What a locked display reports: nothing, or a few pixels.
        assert_eq!(grid(0, 0), None);
        assert_eq!(
            grid(1, 1117),
            None,
            "one column would wrap away the history"
        );
        assert_eq!(grid(30, 1117), None);
        assert_eq!(grid(1728, 1), None);
        // A small but real window still resizes the shells.
        assert_eq!(grid(400, 300), Some((46, 14)));
    }
}

#[cfg(test)]
mod strip_row_tests {
    use super::strip_row;

    #[test]
    fn band_is_centred_in_a_taller_strip() {
        // Strip alone: the band is the strip.
        assert_eq!(strip_row(26.0, 26.0), (26.0, 0.0));
        // Title bar taller than the band: centred, whole pixels.
        assert_eq!(strip_row(52.0, 26.0), (26.0, 13.0));
        assert_eq!(strip_row(53.0, 26.0), (26.0, 13.0));
        // Never taller than the strip itself.
        assert_eq!(strip_row(20.0, 26.0), (20.0, 0.0));
    }
}

#[cfg(test)]
mod tab_bar_tests {
    use super::*;

    const PAD: f32 = 8.0;
    const CELL: (f32, f32) = (8.4, 18.0);
    /// What a Retina window's transparent title bar reserves.
    const LIGHTS: f32 = 56.0;

    /// Padded all round, `padding_y = padding`: the layout before 3.13.
    fn chrome(tab_bar: TabBar, lights: f32) -> Chrome {
        Chrome {
            width: 1000.0,
            height: 700.0,
            padding: PAD,
            padding_y: PAD,
            cell: CELL,
            lights,
            tab_bar,
            banner: 0.0,
        }
    }

    /// The defaults: side padding only, no title bar.
    fn bare(tab_bar: TabBar) -> Chrome {
        Chrome {
            padding_y: 0.0,
            ..chrome(tab_bar, 0.0)
        }
    }

    #[test]
    fn with_the_defaults_the_grid_meets_the_top_and_bottom_edges() {
        for bar in [TabBar::Sidebar, TabBar::Hidden] {
            let c = bare(bar);
            assert_eq!(c.grid_top(), 0.0, "{bar:?}: no band above row 0");
            let rows = c.grid_size().1;
            assert_eq!(rows, (700.0 / CELL.1).floor() as u16, "{bar:?}");
            // Below the last row: only what is left of a row.
            let below = c.height - (c.grid_top() + rows as f32 * CELL.1);
            assert!((0.0..CELL.1).contains(&below), "{bar:?}: {below}");
            // The sides keep their padding.
            assert_eq!(
                c.grid_size().0,
                ((1000.0 - PAD * 2.0) / CELL.0).floor() as u16
            );
            // The sidebar floats a cell in from the top.
            let g = c.sidebar(30, 10);
            assert_eq!(g.rect[1], CELL.0);
        }
    }

    /// `decorations = true` with `titlebar = "transparent"`: the lights
    /// float over the canvas and their band is reserved as before, with
    /// or without top padding.
    #[test]
    fn a_transparent_title_bar_still_reserves_the_lights_band() {
        for bar in [TabBar::Sidebar, TabBar::Hidden, TabBar::Bottom] {
            let c = Chrome {
                lights: LIGHTS,
                ..bare(bar)
            };
            assert_eq!(c.grid_top(), LIGHTS, "{bar:?}");
            assert!(c.drags(LIGHTS - 1.0) && !c.drags(LIGHTS), "{bar:?}");
            assert_eq!(chrome(bar, LIGHTS).grid_top(), PAD + LIGHTS, "{bar:?}");
        }
        let c = Chrome {
            lights: LIGHTS,
            ..bare(TabBar::Sidebar)
        };
        assert_eq!(c.grid_size().1, ((700.0 - LIGHTS) / CELL.1).floor() as u16);
        assert_eq!(
            c.sidebar(30, 10).rect[1],
            LIGHTS + CELL.0,
            "the sidebar sits under them"
        );
    }

    #[test]
    fn a_pane_border_stays_inside_the_window() {
        let win = (1000.0, 700.0);
        let t = 2.0;
        let inside = |r: [f32; 4]| {
            r[0] >= 0.0 && r[1] >= 0.0 && r[0] + r[2] <= win.0 && r[1] + r[3] <= win.1
        };
        // A pane on row 0 with no top padding: the top edge is the pane's
        // own first pixel row, not a row above the window.
        let [top, bottom, left, right] = pane_border([PAD, 0.0, 400.0, 360.0], t, win);
        assert_eq!(top, [PAD - t, 0.0, 400.0 + 2.0 * t, t]);
        assert_eq!(bottom[1], 360.0, "the bottom edge is outside, as ever");
        assert_eq!((left[1], left[3]), (0.0, 360.0 + t));
        assert_eq!(right[0], PAD + 400.0);
        // Away from the edges it is the frame it always was.
        let [top, bottom, left, right] = pane_border([PAD, 100.0, 400.0, 360.0], t, win);
        assert_eq!(top, [PAD - t, 100.0 - t, 400.0 + 2.0 * t, t]);
        assert_eq!(bottom, [PAD - t, 460.0, 400.0 + 2.0 * t, t]);
        assert_eq!(left, [PAD - t, 100.0 - t, t, 360.0 + 2.0 * t]);
        assert_eq!(right, [PAD + 400.0, 100.0 - t, t, 360.0 + 2.0 * t]);
        // The last row ending a pixel above the bottom edge, and a pane
        // flush with both sides (`padding = 0`): every edge on screen.
        for r in pane_border([0.0, 340.0, 1000.0, 359.0], t, win) {
            assert!(inside(r), "{r:?}");
        }
        let [_, bottom, left, right] = pane_border([0.0, 340.0, 1000.0, 359.0], t, win);
        assert_eq!(bottom[1], 700.0 - t);
        assert_eq!((left[0], right[0]), (0.0, 1000.0 - t));
    }

    /// The bell's flash is the window's own frame, not the pane's, so a
    /// lone pane (no lines of its own) still flashes, on all four edges.
    #[test]
    fn a_bell_flash_shows_with_a_lone_pane() {
        let lone = [[PAD, 0.0, 980.0, 684.0]];
        assert!(
            pane_dividers(
                &lone,
                Some(0),
                [0.0, 0.0, 1000.0, 700.0],
                2.0,
                dividers_tests::OPEN
            )
            .is_empty()
        );
        let (win, t) = ((1000.0, 700.0), 4.0);
        let [top, bottom, left, right] = bell_flash_border(win, t);
        assert_eq!(top, [0.0, 0.0, 1000.0, t]);
        assert_eq!(bottom, [0.0, 700.0 - t, 1000.0, t]);
        assert_eq!(left, [0.0, 0.0, t, 700.0]);
        assert_eq!(right, [1000.0 - t, 0.0, t, 700.0]);
    }

    fn tabs() -> Vec<TabLabel> {
        ["1", "vim", "3"]
            .iter()
            .enumerate()
            .map(|(i, n)| TabLabel {
                name: n.to_string(),
                active: i == 1,
                mark: None,
            })
            .collect()
    }

    fn win<'a>(tabs: &'a [TabLabel]) -> WindowRender<'a> {
        WindowRender {
            session: Some("main"),
            tabs,
            sync: false,
            master: false,
            masters: 1,
            zoomed: false,
            diff_staged: None,
            key_mode: None,
            stack_bars: &[],
            notice: None,
            tab_popup: false,
            sticky_mode: false,
            sidebar: None,
            marks: &[],
            toasts: &[],
        }
    }

    #[test]
    fn a_hidden_bar_gives_the_grid_the_strips_rows() {
        let (top, hidden) = (chrome(TabBar::Top, 0.0), chrome(TabBar::Hidden, 0.0));
        let strip = CELL.1 + PAD;
        assert_eq!(top.strip_h(), strip);
        assert_eq!(hidden.strip_h(), 0.0);
        let rows = |h: f32| ((700.0 - PAD * 2.0 - h) / CELL.1).floor() as u16;
        assert_eq!(top.grid_size().1, rows(strip));
        assert_eq!(hidden.grid_size().1, rows(0.0));
        assert!(hidden.grid_size().1 > top.grid_size().1);
        assert_eq!(hidden.grid_size().0, top.grid_size().0, "columns unchanged");
        assert_eq!(hidden.grid_top(), PAD);
        assert_eq!(top.grid_top(), PAD + strip);
        // A bottom strip costs the same rows as a top one.
        assert_eq!(chrome(TabBar::Bottom, 0.0).grid_size(), top.grid_size());
    }

    #[test]
    fn the_grid_never_sits_under_the_traffic_lights() {
        // Top: the strip is the title bar, as tall as it.
        assert_eq!(chrome(TabBar::Top, LIGHTS).grid_top(), PAD + LIGHTS);
        // Hidden and bottom: the lights' band stays clear on its own.
        for bar in [TabBar::Hidden, TabBar::Bottom] {
            assert_eq!(chrome(bar, LIGHTS).grid_top(), PAD + LIGHTS, "{bar:?}");
        }
        // And the bottom strip is one row, not the title bar's height.
        assert_eq!(chrome(TabBar::Bottom, LIGHTS).strip_h(), CELL.1 + PAD);
    }

    #[test]
    fn a_bottom_bar_puts_the_grid_at_the_top_and_its_tabs_at_the_bottom() {
        let c = chrome(TabBar::Bottom, 0.0);
        assert_eq!(c.grid_top(), PAD, "row 0 starts at the top padding");
        let strip_y = c.strip_y().unwrap();
        assert_eq!(strip_y, 700.0 - c.strip_h());
        let grid_bottom = c.grid_top() + c.grid_size().1 as f32 * CELL.1;
        assert!(grid_bottom <= strip_y - PAD, "{grid_bottom} vs {strip_y}");

        let t = tabs();
        let st = compose_strip(&win(&t), "");
        let bounds = strip_tab_bounds(&st, &c, PAD, 2.0);
        assert_eq!(bounds.len(), 3);
        let [x, _, w, _] = bounds[1].1;
        let mid_x = x + w / 2.0;
        assert_eq!(
            hit_tab(&bounds, mid_x, strip_y + c.strip_h() / 2.0),
            Some("1")
        );
        assert_eq!(
            hit_tab(&bounds, mid_x, c.strip_h() / 2.0),
            None,
            "nothing up top"
        );
        assert_eq!(
            hit_tab(&bounds, mid_x, strip_y),
            None,
            "the hairline isn't a tab"
        );

        // The top bar the other way round.
        let c = chrome(TabBar::Top, 0.0);
        let bounds = strip_tab_bounds(&st, &c, PAD, 2.0);
        assert_eq!(hit_tab(&bounds, mid_x, c.strip_h() / 2.0), Some("1"));
        assert_eq!(hit_tab(&bounds, mid_x, 700.0 - c.strip_h() / 2.0), None);
        // A hidden bar has nothing to click.
        assert!(strip_tab_bounds(&st, &chrome(TabBar::Hidden, 0.0), PAD, 2.0).is_empty());
    }

    #[test]
    fn a_click_on_the_grids_first_row_is_row_zero_in_every_mode() {
        for bar in [TabBar::Sidebar, TabBar::Hidden, TabBar::Bottom, TabBar::Top] {
            for lights in [0.0, LIGHTS] {
                for padding_y in [0.0, PAD] {
                    let c = Chrome {
                        padding_y,
                        ..chrome(bar, lights)
                    };
                    let at = format!("{bar:?} lights={lights} padding_y={padding_y}");
                    let (x, y) = (PAD + 1.0, c.grid_top() + 1.0);
                    assert_eq!(c.cell_at(x, y), (0, 0), "{at}");
                    let (x, y) = (x + CELL.0 * 3.0, y + CELL.1 * 2.0);
                    assert_eq!(c.cell_at(x, y), (3, 2), "{at}");
                    // Just above row 0 is not row 1, nor is the very top.
                    assert_eq!(c.cell_at(PAD + 1.0, c.grid_top() - 1.0).1, 0, "{at}");
                    assert_eq!(c.cell_at(PAD + 1.0, 0.0).1, 0, "{at}");
                }
            }
        }
        // A bottom bar: the last row is right above the strip.
        let c = chrome(TabBar::Bottom, 0.0);
        let last = c.grid_size().1 - 1;
        let y = c.grid_top() + last as f32 * CELL.1 + 1.0;
        assert_eq!(c.cell_at(PAD + 1.0, y).1, last);
    }

    /// The locked-sessions band takes a row of its own right under the
    /// top band, in every tab-bar mode: the grid starts below it and is a
    /// row shorter, so it covers no text and no text covers it, a click
    /// below it is still on row 0, and it doesn't drag the window.
    #[test]
    fn the_locked_band_takes_a_row_under_the_top_band() {
        let band = CELL.1 + PAD;
        for bar in [TabBar::Sidebar, TabBar::Hidden, TabBar::Bottom, TabBar::Top] {
            for lights in [0.0, LIGHTS] {
                let plain = chrome(bar, lights);
                let c = Chrome {
                    banner: band,
                    ..chrome(bar, lights)
                };
                let at = format!("{bar:?} lights={lights}");
                assert_eq!(plain.banner_rect(), None, "{at}");
                let [x, y, w, h] = c.banner_rect().unwrap();
                assert_eq!((x, w, h), (0.0, c.width, band), "{at}");
                assert_eq!(
                    y,
                    plain.grid_top() - plain.padding_y,
                    "{at}: under the top band"
                );
                assert_eq!(c.grid_top(), plain.grid_top() + band, "{at}");
                assert!(y + h <= c.grid_top(), "{at}: over the grid");
                let rows = |c: &Chrome| c.grid_size().1;
                assert!(rows(&c) < rows(&plain), "{at}: took no row");
                assert!(rows(&plain) - rows(&c) <= 2, "{at}");
                assert_eq!(c.cell_at(PAD + 1.0, c.grid_top() + 1.0), (0, 0), "{at}");
                assert!(!c.drags(y + 1.0), "{at}: the band drags");
                assert_eq!(c.drags(1.0), plain.drags(1.0), "{at}");
            }
        }
    }

    #[test]
    fn the_strip_and_the_lights_band_drag_the_window() {
        let top = chrome(TabBar::Top, 0.0);
        assert!(top.drags(1.0) && !top.drags(top.grid_top()));
        let bottom = chrome(TabBar::Bottom, 0.0);
        assert!(!bottom.drags(1.0));
        assert!(bottom.drags(699.0));
        assert!(!bottom.drags(bottom.strip_y().unwrap() - 1.0));
        assert!(!chrome(TabBar::Hidden, 0.0).drags(1.0));
        let lit = chrome(TabBar::Hidden, LIGHTS);
        assert!(lit.drags(10.0) && !lit.drags(lit.grid_top()));
    }

    #[test]
    fn the_popup_is_only_for_a_hidden_bar() {
        let t = tabs();
        let mut w = win(&t);
        w.tab_popup = true;
        w.notice = Some("refused");
        for bar in [TabBar::Top, TabBar::Bottom] {
            assert!(
                compose_popup(&w, bar).is_none(),
                "{bar:?}: the strip says it"
            );
        }
        assert!(compose_popup(&w, TabBar::Hidden).is_some());
        // The sidebar setting keeps the card for a flash and a notice.
        assert!(compose_popup(&w, TabBar::Sidebar).is_some());
        // Nothing to say, nothing drawn.
        let quiet = win(&t);
        assert!(compose_popup(&quiet, TabBar::Hidden).is_none());
    }

    #[test]
    fn the_popup_lists_the_session_and_its_tabs() {
        let t = tabs();
        let mut w = win(&t);
        w.tab_popup = true;
        let p = compose_popup(&w, TabBar::Hidden).unwrap();
        // Unnamed tabs are their number; a named one adds its name.
        assert_eq!(p.text, "main   1  2 vim  3");
        assert_eq!((p.lines, p.cols), (1, p.text.chars().count()));
        // The active tab's pill covers "2 vim".
        assert_eq!(p.active, Some((0, 10, 5)));
        assert_eq!(&p.text[10..15], "2 vim");
        // Spans partition the text (glyphon drops bytes outside them).
        let covered: usize = p.spans.iter().map(|(r, _)| r.len()).sum();
        assert_eq!(covered, p.text.len());
    }

    #[test]
    fn a_notice_rides_in_the_popup_under_the_tabs() {
        let t = tabs();
        let mut w = win(&t);
        w.notice = Some("tab 2 would close");
        let p = compose_popup(&w, TabBar::Hidden).unwrap();
        assert_eq!(p.text, "tab 2 would close", "no tabs unless asked for");
        assert!(p.spans.iter().all(|(_, k)| *k == 5));
        w.tab_popup = true;
        let p = compose_popup(&w, TabBar::Hidden).unwrap();
        assert_eq!(p.text, "main   1  2 vim  3\ntab 2 would close");
        assert_eq!(p.lines, 2);
        assert_eq!(p.cols, 18);
    }

    #[test]
    fn the_badge_shows_a_sticky_mode_and_sync_only_when_hidden() {
        let t = tabs();
        let mut w = win(&t);
        w.key_mode = Some("tabs");
        assert!(
            compose_badge(&w, TabBar::Hidden).is_none(),
            "a group, not sticky"
        );
        w.key_mode = Some("resize");
        w.sticky_mode = true;
        let (text, chips, _) = compose_badge(&w, TabBar::Hidden).unwrap();
        assert_eq!(text, "RESIZE");
        assert_eq!(chips, vec![(0..6, true)]);
        w.sync = true;
        let (text, chips, _) = compose_badge(&w, TabBar::Hidden).unwrap();
        assert_eq!(text, "RESIZE   SYNC");
        assert_eq!(chips[1], (9..13, false));
        assert!(compose_badge(&w, TabBar::Sidebar).is_some());
        assert!(compose_badge(&w, TabBar::Top).is_none());
        assert!(compose_badge(&w, TabBar::Bottom).is_none());
    }

    #[test]
    fn grid_rows_are_cut_around_the_popup() {
        let card = [400.0, 600.0, 200.0, 40.0];
        let badge = [900.0, 610.0, 80.0, 30.0];
        // A row clear of both draws full width.
        let (g, n) = row_gaps(&[card, badge], 100.0, 118.0, 1000);
        assert_eq!(&g[..n], &[(0, 1000)]);
        // A row through both: three stretches, left to right.
        let (g, n) = row_gaps(&[badge, card], 615.0, 633.0, 1000);
        assert_eq!(&g[..n], &[(0, 400), (600, 900), (980, 1000)]);
        // Through the card only.
        let (g, n) = row_gaps(&[card, badge], 600.0, 608.0, 1000);
        assert_eq!(&g[..n], &[(0, 400), (600, 1000)]);
        // The sidebar too, whichever order they come in.
        let side = [0.0, 0.0, 300.0, 700.0];
        let (g, n) = row_gaps(&[badge, side, card], 615.0, 633.0, 1000);
        assert_eq!(&g[..n], &[(300, 400), (600, 900), (980, 1000)]);
        let (g, n) = row_gaps(&[side, card, badge], 100.0, 118.0, 1000);
        assert_eq!(&g[..n], &[(300, 1000)]);
    }

    use crate::sidebar::FootLine;

    fn item(
        tab: Option<usize>,
        name: &'static str,
        current: bool,
        process: &'static str,
        running: bool,
    ) -> SidebarItem<'static> {
        SidebarItem {
            tab,
            name,
            current,
            process,
            running,
            edit: None,
            marks: &[],
            remote: false,
        }
    }

    /// `main` (this window's: tab 1 `zsh`, tab 2 `vim` current running
    /// `nvim`), `work` (tab 1 `logs` running `tail`), `old` (saved).
    fn sidebar_items() -> Vec<SidebarItem<'static>> {
        vec![
            item(None, "main", true, "", true),
            item(Some(0), "", false, "zsh", true),
            item(Some(1), "vim", true, "nvim", true),
            item(None, "work", false, "", true),
            item(Some(0), "logs", false, "tail", true),
            item(None, "old", false, "", false),
        ]
    }

    fn foot_lines() -> Vec<FootLine> {
        let chip = |k: &str, d: &str| (k.to_string(), d.to_string());
        vec![
            FootLine::Text("work tab 1 logs · tail".into()),
            FootLine::Keys(vec![
                chip("Enter", "go"),
                chip("r", "rename"),
                chip("x", "close"),
            ]),
            FootLine::Keys(vec![chip("/", "search"), chip("n", "new tab")]),
        ]
    }

    fn overlay<'a>(
        items: &'a [SidebarItem<'a>],
        foot: &'a [FootLine],
        selected: usize,
    ) -> SidebarOverlay<'a> {
        SidebarOverlay {
            title: "⌘T  tabs",
            query: None,
            items,
            selected,
            foot,
        }
    }

    fn kind_at(st: &SidebarText, needle: &str) -> u8 {
        let at = st.text.find(needle).unwrap();
        st.spans.iter().find(|(r, _)| r.contains(&at)).unwrap().1
    }

    #[test]
    fn the_sidebar_lists_the_tree_with_each_tabs_program_at_the_right() {
        let items = sidebar_items();
        let foot = foot_lines();
        let sb = overlay(&items, &foot, 4);
        let st = compose_sidebar(&sb, 24, 14);
        let lines: Vec<&str> = st.text.split('\n').collect();
        let row =
            |l: &str, r: &str| format!("{l}{}{r}", " ".repeat(24 - l.chars().count() - r.len()));
        assert_eq!(
            lines,
            [
                "⌘T  tabs".to_string(),
                String::new(),
                "main".into(),
                row("   1", "zsh"),
                row(" ● 2 vim", "nvim"),
                "work".into(),
                row("   1 logs", "tail"),
                row("old", "saved"),
                String::new(),
                String::new(),
                "work tab 1 logs · tail".into(),
                // The chips wrap between chips, never inside one.
                "Enter go · r rename".into(),
                "x close".into(),
                "/ search · n new tab".into(),
            ]
        );
        assert_eq!(st.select_line, Some(6));
        assert_eq!(st.caret, None);
        // Spans partition the text (glyphon drops bytes outside them).
        let covered: usize = st.spans.iter().map(|(r, _)| r.len()).sum();
        assert_eq!(covered, st.text.len());
        // The current tab: `●` and accent text, no pill. Others: a dim
        // number and plain text. Programs and "saved" are dim.
        assert_eq!(st.text.matches('●').count(), 1);
        assert_eq!(kind_at(&st, "●"), 0);
        assert_eq!(kind_at(&st, " vim"), 0);
        assert_eq!(kind_at(&st, " logs"), 2);
        assert_eq!(kind_at(&st, "nvim"), 1);
        assert_eq!(kind_at(&st, "saved"), 1);
        // The current session in the accent, another in the session green.
        assert_eq!(kind_at(&st, "main"), 0);
        assert_eq!(kind_at(&st, "work\n"), 3);
    }

    #[test]
    fn the_foot_wraps_its_chips_between_chips() {
        let chip = |k: &str, d: &str| (k.to_string(), d.to_string());
        let foot = [FootLine::Keys(vec![
            chip("Enter", "go"),
            chip("r", "rename"),
            chip("x", "close"),
            chip("H L", "move"),
        ])];
        let lines: Vec<String> = sidebar_foot(&foot, 24)
            .into_iter()
            .map(|l| l.into_iter().map(|(s, _)| s).collect())
            .collect();
        assert_eq!(lines, ["Enter go · r rename", "x close · H L move"]);
        let lines = sidebar_foot(&foot, 40);
        assert_eq!(lines.len(), 1, "one line where it fits");
        // A key is accent, what it does dim.
        assert_eq!(lines[0][0], ("Enter".to_string(), 0));
        assert_eq!(lines[0][1], (" go".to_string(), 1));
    }

    #[test]
    fn a_narrow_sidebar_cuts_the_name_before_the_program() {
        let items = sidebar_items();
        let foot = foot_lines();
        let sb = overlay(&items, &foot, 0);
        let st = compose_sidebar(&sb, 12, 20);
        let lines: Vec<&str> = st.text.split('\n').collect();
        assert_eq!(lines[6], "   1 l… tail", "the name gives way first");
        assert_eq!(lines[4], " ● 2 v… nvim");
        assert_eq!(lines[7], "old    saved");
        // Narrower still: the program is cut too, the number stays.
        let st = compose_sidebar(&sb, 9, 20);
        let lines: Vec<&str> = st.text.split('\n').collect();
        assert!(
            lines[6].starts_with("   1") && lines[6].ends_with("t…"),
            "{}",
            lines[6]
        );
        assert!(lines.iter().all(|l| l.chars().count() <= 9), "{lines:?}");
    }

    #[test]
    fn the_highlight_is_a_quiet_tint_of_the_accent() {
        let theme = ThemeColors::default();
        let h = sidebar_highlight(&theme);
        // A fifth of the accent (#ff9e64) into the panel (#21222c).
        assert_eq!(h, [77, 59, 55]);
        assert_eq!(h, mix(theme.border_active, theme.bg, 0.2));
        assert_ne!(h, theme.border_active);
        assert_ne!(h, theme.finder_select_bg, "not the finder's full bar");
    }

    #[test]
    fn the_edit_field_replaces_the_name_with_the_caret_at_the_cursor() {
        let mut items = sidebar_items();
        items[4].edit = Some(("signals", 3));
        let foot = [FootLine::Prompt("Enter save · Esc cancel".into())];
        let sb = overlay(&items, &foot, 4);
        let st = compose_sidebar(&sb, 24, 12);
        let lines: Vec<&str> = st.text.split('\n').collect();
        assert_eq!(lines[6], "   1 signals", "no program while editing");
        assert_eq!(st.caret, Some((6, "   1 sig".len())));
        assert_eq!(lines[11], "Enter save · Esc cancel", "the one prompt");
        // Longer than the row: it scrolls to keep the cursor in view.
        items[4].edit = Some(("abcdefghijklmnopqrstuvwxyz", 26));
        let sb = overlay(&items, &foot, 4);
        let st = compose_sidebar(&sb, 12, 12);
        let lines: Vec<&str> = st.text.split('\n').collect();
        assert_eq!(lines[6], "   1 uvwxyz");
        assert_eq!(st.caret, Some((6, lines[6].len())));
        // A session row's name, and the current tab's (its `●` stays).
        let mut items = sidebar_items();
        items[3].edit = Some(("work", 2));
        let sb = overlay(&items, &foot, 3);
        assert_eq!(compose_sidebar(&sb, 24, 12).caret, Some((5, 2)));
        let mut items = sidebar_items();
        items[2].edit = Some(("vim", 0));
        let sb = overlay(&items, &foot, 2);
        let st = compose_sidebar(&sb, 24, 12);
        assert_eq!(st.text.split('\n').nth(4), Some(" ● 2 vim"));
        assert_eq!(st.caret, Some((4, " ● 2 ".len())));
    }

    #[test]
    fn a_short_sidebar_scrolls_and_gives_up_its_foot_before_its_rows() {
        let items = sidebar_items();
        let foot = foot_lines();
        let sb = SidebarOverlay {
            query: Some("a-rather-long-query"),
            ..overlay(&items, &foot, 4)
        };
        // Eight lines: title, search and a blank, then the tree keeps
        // three rows and the foot gets what is left after a blank.
        let st = compose_sidebar(&sb, 12, 8);
        let lines: Vec<&str> = st.text.split('\n').collect();
        assert_eq!(lines.len(), 8);
        assert_eq!(lines[1], "/long-query", "the query's end, where you type");
        assert_eq!(st.caret, Some((1, usize::MAX)));
        assert_eq!(lines[3], "work");
        assert_eq!(st.select_line, Some(4), "scrolled to the highlight");
        assert_eq!(&lines[6..], ["", "work tab 1 …"]);
        // Nothing matches: it says so.
        let none = SidebarOverlay { items: &[], ..sb };
        let st = compose_sidebar(&none, 20, 10);
        assert!(st.text.contains("no matches"));
        assert_eq!(st.select_line, None);
    }

    /// The delete question takes the foot, wrapped to the panel, the
    /// tree still showing which row it is about.
    #[test]
    fn the_question_is_the_whole_foot() {
        let items = sidebar_items();
        let foot = [FootLine::Prompt(
            "Delete work? 1 shell will be killed · y delete · any other key cancel".into(),
        )];
        let sb = SidebarOverlay {
            title: "⌘S  sessions",
            ..overlay(&items, &foot, 3)
        };
        let st = compose_sidebar(&sb, 32, 12);
        let lines: Vec<&str> = st.text.split('\n').collect();
        assert_eq!(lines.len(), 12);
        assert_eq!(
            &lines[8..],
            [
                "",
                "Delete work? 1 shell will be",
                "killed · y delete · any other",
                "key cancel",
            ]
        );
        assert_eq!(st.select_line, Some(5), "on the session it asks about");
        let covered: usize = st.spans.iter().map(|(r, _)| r.len()).sum();
        assert_eq!(covered, st.text.len());
        // A short panel keeps three rows of tree and cuts the question.
        let st = compose_sidebar(&sb, 32, 7);
        let lines: Vec<&str> = st.text.split('\n').collect();
        assert_eq!(lines.len(), 7);
        assert_eq!(&lines[5..], ["", "Delete work? 1 shell will be"]);
        // Wrapping: between words, a word too long for a line cut to it.
        assert_eq!(wrap_words("ab cd ef", 5), ["ab cd", "ef"]);
        assert_eq!(wrap_words("abcdefgh x", 4), ["abc…", "x"]);
        assert!(wrap_words("", 4).is_empty());
    }

    /// `n` session rows of `name`, for sizing.
    fn rows_of(n: usize, name: &'static str) -> Vec<SidebarItem<'static>> {
        (0..n).map(|_| item(None, name, false, "", true)).collect()
    }

    #[test]
    fn the_panel_floats_and_fits_what_it_holds() {
        let side = chrome(TabBar::Sidebar, LIGHTS);
        assert_eq!(side.grid_size(), chrome(TabBar::Hidden, LIGHTS).grid_size());
        assert_eq!(side.strip_y(), None);
        let foot = foot_lines();
        let geom = |items: &[SidebarItem]| {
            let sb = overlay(items, &foot, 0);
            let (cols, lines) = sidebar_want(&sb);
            (side.sidebar(cols, lines), lines)
        };
        // Three rows: inset a cell from the top (under the lights) and
        // the left, shorter than the window, every line it wants.
        let three = rows_of(3, "main");
        let (g3, want) = geom(&three);
        assert_eq!((g3.rect[0], g3.rect[1]), (CELL.0, LIGHTS + CELL.0));
        assert_eq!(g3.lines, want);
        assert!(g3.rect[3] < 700.0 / 3.0, "{:?}", g3.rect);
        assert_eq!(
            (g3.text_left, g3.text_top),
            (CELL.0 * 2.0, LIGHTS + CELL.0 + 9.0)
        );
        // More rows: taller by exactly them.
        let (g5, _) = geom(&rows_of(5, "main"));
        assert_eq!(g5.rect[3], g3.rect[3] + 2.0 * CELL.1);
        // More than fit: it stops at the window's height less the insets
        // and lets the list scroll, the foot still at its bottom.
        let many = rows_of(100, "main");
        let (gm, want) = geom(&many);
        assert!(want > gm.lines);
        let bottom = gm.rect[1] + gm.rect[3];
        assert!(
            bottom <= 700.0 - CELL.0 && bottom > 700.0 - CELL.0 - CELL.1,
            "{bottom}"
        );
        let st = compose_sidebar(&overlay(&many, &foot, 50), gm.cols, gm.lines);
        let lines: Vec<&str> = st.text.split('\n').collect();
        assert_eq!(lines.len(), gm.lines);
        assert_eq!(lines[lines.len() - 4], "work tab 1 logs · tail");
        assert!(st.select_line.is_some());
        // As wide as its longest row, within 24 to 40 columns.
        assert_eq!(g3.cols, 24, "short names: the least");
        let long: &'static str = "a-session-name-of-thirty-one-ch";
        let (gl, _) = geom(&rows_of(1, long));
        assert_eq!(gl.cols, 31);
        assert_eq!(gl.rect[2], 31.0 * CELL.0 + 2.0 * CELL.0);
        let (gx, _) = geom(&rows_of(
            1,
            "a-session-name-far-longer-than-forty-columns-wide",
        ));
        assert_eq!(gx.cols, 40);
        let mut tabs = rows_of(1, "s");
        tabs.push(item(
            Some(8),
            "twenty-two-characters",
            false,
            "claude",
            true,
        ));
        // Three of gutter, "9 " and the name, two of gap and the program.
        assert_eq!(geom(&tabs).0.cols, 3 + 2 + 21 + 2 + 6);
        // A narrow window gives it a share of its width.
        let n = Chrome {
            width: 300.0,
            ..side
        }
        .sidebar(30, 10);
        assert!(n.rect[2] <= 120.0 && n.cols > 0, "{n:?}");
        // A sliver of a window: nothing fits, and nothing breaks.
        let s = Chrome {
            width: 10.0,
            height: 10.0,
            ..side
        }
        .sidebar(30, 10);
        assert_eq!((s.cols, s.lines), (0, 0));
        let items = sidebar_items();
        assert!(
            compose_sidebar(&overlay(&items, &foot, 0), s.cols, s.lines)
                .text
                .is_empty()
        );
    }

    /// The panel is the terminal's own glass: its background colour at
    /// the window's opacity, with nothing of the window's background
    /// under it, so the two don't add up to a near-opaque panel.
    #[test]
    fn the_panel_is_the_terminals_glass_with_no_background_under_it() {
        let theme = ThemeColors {
            bg_opacity: 0.85,
            ..ThemeColors::default()
        };
        let win = (1000.0, 700.0);
        let g = chrome(TabBar::Sidebar, LIGHTS).sidebar(30, 12);
        assert!(g.radius >= 4.0, "rounded: {}", g.radius);
        let panel = sidebar_panel(&g, 2.0, &theme);
        let fill: Vec<&Rect> = panel.iter().filter(|r| r.alpha < 1.0).collect();
        assert!(!fill.is_empty());
        for r in &fill {
            assert_eq!((r.color, r.alpha), (theme.bg, 0.85));
        }
        // The hairline is opaque `border_inactive`, inside the panel.
        let [x, y, w, h] = g.rect;
        for r in panel.iter().filter(|r| r.alpha == 1.0) {
            assert_eq!(r.color, theme.border_inactive);
            assert!(r.x >= x && r.y >= y && r.x + r.w <= x + w + 0.01 && r.y + r.h <= y + h);
        }
        let around = window_bg_around(win, &g, &theme);
        for r in &around {
            assert_eq!((r.color, r.alpha), (theme.bg, 0.85));
        }
        // Every pixel of the window is the background or the panel's
        // fill, exactly once: no background under the panel, and no gap
        // round its rounded corners.
        let hits = |rs: &[&Rect], px: f32, py: f32| {
            rs.iter()
                .filter(|r| px >= r.x && px < r.x + r.w && py >= r.y && py < r.y + r.h)
                .count()
        };
        let around: Vec<&Rect> = around.iter().collect();
        let mut inside = 0;
        let mut py = 0.5;
        while py < win.1 {
            let mut px = 0.5;
            while px < win.0 {
                let (b, f) = (hits(&around, px, py), hits(&fill, px, py));
                assert_eq!(b + f, 1, "({px}, {py}): background {b}, panel {f}");
                inside += f;
                px += if (x - 2.0..x + 20.0).contains(&px) {
                    1.0
                } else {
                    7.0
                };
            }
            py += if (y - 2.0..y + 20.0).contains(&py) || (y + h - 20.0..y + h + 2.0).contains(&py)
            {
                1.0
            } else {
                5.0
            };
        }
        assert!(inside > 0);
        // The corners are cut: the panel's own corner pixel is background.
        assert_eq!(hits(&fill, x + 0.5, y + 0.5), 0);
        assert_eq!(hits(&around, x + 0.5, y + 0.5), 1);
        assert_eq!(hits(&fill, x + w / 2.0, y + 0.5), 1);
    }
}

#[cfg(test)]
fn build_row_spans(
    term: &ply_term::Term,
    row: u16,
    theme: &ThemeColors,
) -> (String, Vec<SpanEntry>, Vec<CellRange>) {
    let (_rows, cols) = term.size();
    let mut text = String::new();
    let mut spans: Vec<SpanEntry> = Vec::new();
    let mut cells: Vec<CellRange> = Vec::new();
    let mut run_start: usize = 0;
    let mut run_color: Option<[u8; 3]> = None;
    let mut run_bold = false;
    let mut run_italic = false;
    let mut run_is_ws = false;
    for col in 0..cols {
        let cell = term.cell(row, col);
        if cell.is_some_and(|c| c.is_wide_continuation()) {
            continue;
        }
        let (fg, bold, italic, glyph): (_, _, _, &str) = match cell {
            Some(c) => {
                let (fg, _bg) = palette::resolve_fg_bg(c, theme);
                let raw = c.contents();
                let g: &str = if raw.is_empty() { " " } else { raw };
                (fg, c.bold(), c.italic(), g)
            }
            None => (theme.fg, false, false, " "),
        };
        let is_ws = glyph.is_empty() || glyph == " ";
        let same_run =
            run_color == Some(fg) && run_bold == bold && run_italic == italic && run_is_ws == is_ws;
        if !same_run {
            if let Some(color) = run_color
                && text.len() > run_start
            {
                spans.push(SpanEntry {
                    range: run_start..text.len(),
                    color,
                    bold: run_bold,
                    italic: run_italic,
                });
            }
            run_start = text.len();
            run_color = Some(fg);
            run_bold = bold;
            run_italic = italic;
            run_is_ws = is_ws;
        }
        let start = text.len() as u32;
        text.push_str(glyph);
        cells.push(CellRange {
            start,
            end: text.len() as u32,
            cols: if cell.is_some_and(|c| c.is_wide()) {
                2
            } else {
                1
            },
        });
    }
    if let Some(c) = run_color
        && text.len() > run_start
    {
        spans.push(SpanEntry {
            range: run_start..text.len(),
            color: c,
            bold: run_bold,
            italic: run_italic,
        });
    }
    (text, spans, cells)
}

/// Secondary ("dim") text on a popup card: 70% of the way from the card's
/// own background to the foreground. Enough separation to read as
/// secondary, enough contrast to still be legible on any theme.
fn dim_on_card(fg: u8, card_bg: u8) -> u8 {
    (card_bg as f32 + (fg as f32 - card_bg as f32) * 0.70).round() as u8
}

/// FNV-1a mix step. Cheap, decent quality for short row digests.
/// Append `text` to `content` and record `[start..end] = kind` in `ranges`.
/// Kind tags align with the match in the finder render block:
///   0 default · 1 dim · 2 accent · 3 number · 4 match · 5 prompt
/// A rounded-looking pill from three stacked rects (the quad pipeline
/// has no corner radius): a full-height core inset by `r`, then two
/// progressively wider, shorter layers that fake the curve.
fn push_pill(rects: &mut Vec<Rect>, x: f32, y: f32, w: f32, h: f32, r: f32, color: [u8; 3]) {
    let layers = [(r, 0.0), (r * 0.45, r * 0.3), (r * 0.12, r * 0.75)];
    for (dx, dy) in layers {
        if w > dx * 2.0 && h > dy * 2.0 {
            rects.push(Rect {
                x: x + dx,
                y: y + dy,
                w: w - dx * 2.0,
                h: h - dy * 2.0,
                color,
                ..Default::default()
            });
        }
    }
}

/// Where a caret at byte offset `byte` of buffer line `line` sits: the
/// left edge of the glyph that starts there, or the end of the line when
/// nothing does. Shaped positions, not cell counts, because a glyph
/// from the main font can still be wider than a cell (`→` in Iosevka).
fn caret_x(buffer: &Buffer, line: usize, byte: usize) -> Option<f32> {
    let mut end = None;
    for run in buffer.layout_runs().filter(|r| r.line_i == line) {
        if let Some(g) = run.glyphs.iter().find(|g| g.start <= byte && byte < g.end) {
            return Some(g.x);
        }
        end = Some(run.line_w);
    }
    end
}

fn push_span(
    text: &str,
    kind: u8,
    content: &mut String,
    ranges: &mut Vec<(std::ops::Range<usize>, u8)>,
) {
    let start = content.len();
    content.push_str(text);
    ranges.push((start..content.len(), kind));
}

/// File-picker line: dim the directory portion so the filename pops.
fn style_file_line(
    line: &str,
    content: &mut String,
    ranges: &mut Vec<(std::ops::Range<usize>, u8)>,
) {
    if let Some(idx) = line.rfind('/') {
        let (dir, file) = line.split_at(idx + 1);
        push_span(dir, 1, content, ranges);
        push_span(file, 0, content, ranges);
    } else {
        push_span(line, 0, content, ranges);
    }
}

/// History picker line: "command\u{2003}[✗ N  ]dir" (see `history_row_text`
/// in app.rs). The command in default fg, a failure's badge red, the
/// directory dim. The em space is drawn as two plain spaces.
fn style_history_line(
    line: &str,
    content: &mut String,
    ranges: &mut Vec<(std::ops::Range<usize>, u8)>,
) {
    let Some(at) = line.rfind('\u{2003}') else {
        push_span(line, 0, content, ranges);
        return;
    };
    let (cmd, meta) = line.split_at(at);
    push_span(cmd, 0, content, ranges);
    if let Some(rest) = meta.strip_prefix("\u{2003}✗") {
        // "✗ 1  ~/dir": the badge runs to the two spaces before the dir.
        let end = rest.find("  ").map_or(rest.len(), |i| i + 2);
        push_span("  ✗", 4, content, ranges);
        push_span(&rest[..end], 4, content, ranges);
        push_span(&rest[end..], 1, content, ranges);
    } else {
        push_span("  ", 1, content, ranges);
        push_span(&meta['\u{2003}'.len_utf8()..], 1, content, ranges);
    }
}

/// Ripgrep result line: "path:line: snippet". Path in accent, line number in
/// amber, the ':' separators dim, the snippet in default fg.
fn style_rg_line(line: &str, content: &mut String, ranges: &mut Vec<(std::ops::Range<usize>, u8)>) {
    // Walk to the first ':' (path), then the second ':' (line number).
    let mut bytes = line.bytes().enumerate();
    let mut first_colon: Option<usize> = None;
    for (i, b) in bytes.by_ref() {
        if b == b':' {
            first_colon = Some(i);
            break;
        }
    }
    let Some(p1) = first_colon else {
        push_span(line, 0, content, ranges);
        return;
    };
    let mut second_colon: Option<usize> = None;
    for (i, b) in bytes {
        if b == b':' {
            second_colon = Some(i);
            break;
        }
    }
    let Some(p2) = second_colon else {
        push_span(&line[..p1], 2, content, ranges);
        push_span(&line[p1..], 0, content, ranges);
        return;
    };
    push_span(&line[..p1], 2, content, ranges);
    push_span(":", 1, content, ranges);
    push_span(&line[p1 + 1..p2], 3, content, ranges);
    push_span(":", 1, content, ranges);
    push_span(&line[p2 + 1..], 0, content, ranges);
}

/// Move-pane picker line. Two shapes:
///   - session: "name"       → bright
///   - tab:     "    ▸ name" → marker dim, name bright
fn style_session_line(
    line: &str,
    content: &mut String,
    ranges: &mut Vec<(std::ops::Range<usize>, u8)>,
) {
    match line.strip_prefix("    ▸ ") {
        Some(name) => {
            push_span("    ▸ ", 1, content, ranges);
            push_span(name, 0, content, ranges);
        }
        None => push_span(line, 0, content, ranges),
    }
}

fn fnv_mix(mut h: u64, v: u64) -> u64 {
    h ^= v;
    h = h.wrapping_mul(0x100000001b3);
    h
}

/// Pack a cell into a u64 hash key (content + colors + style flags). `None`
/// (out-of-bounds) folds in a sentinel so empty space is consistent.
fn cell_key(cell: Option<&ply_term::Cell>) -> u64 {
    let Some(c) = cell else {
        return 0xFEFE_FEFE_FEFE_FEFE;
    };
    let mut k: u64 = 0;
    for b in c.contents().bytes() {
        k = k.wrapping_mul(131).wrapping_add(b as u64);
    }
    k ^= color_key(c.fg()) << 1;
    k ^= color_key(c.bg()).rotate_left(17);
    let flags = (c.bold() as u64)
        | ((c.italic() as u64) << 1)
        | ((c.underline() as u64) << 2)
        | ((c.inverse() as u64) << 3)
        | ((c.is_wide() as u64) << 4)
        | ((c.is_wide_continuation() as u64) << 5)
        | ((c.faint() as u64) << 6)
        | ((c.hidden() as u64) << 7)
        | ((c.strikethrough() as u64) << 8)
        | ((c.underline_style() as u64) << 9);
    k ^= flags << 40;
    k ^= color_key(c.underline_color()).rotate_left(29);
    k
}

fn color_key(c: ply_term::Color) -> u64 {
    match c {
        ply_term::Color::Default => 0,
        ply_term::Color::Named(n) => 0x1000 | n.ansi_idx() as u64,
        ply_term::Color::Indexed(i) => 0x2000 | i as u64,
        ply_term::Color::Rgb(r, g, b) => {
            0x3000 | ((r as u64) << 16) | ((g as u64) << 8) | (b as u64)
        }
    }
}

/// Per-pane render cache. One `Buffer` per row, with a content hash, so only
/// rows whose cells actually changed get reshaped — keeps cosmic-text
/// `set_rich_text` (which is O(text length × spans) and slow at ~600ms for a
/// full maximized grid) off the critical path.
struct PaneRenderState {
    rows: Vec<RowRender>,
    /// The last frame that drew this pane: a pane not drawn for a day
    /// (its tab not shown) loses its row buffers (`sweep`), and the frame
    /// that shows it again reshapes it, once.
    drawn: Instant,
    overall_revision: u64,
    /// Track the pane width we last shaped at; if it changes we need to
    /// reshape every row to pick up the new buffer width.
    last_pane_w_px: f32,
}

struct RowRender {
    buffer: Buffer,
    content_hash: u64,
    /// Everything that influenced this row's rects + text last time it
    /// was walked: the parser's row revision, cursor state on this row,
    /// pane width. When it matches, the row is not walked at all and
    /// `rects` is replayed — this is what makes an idle blink frame cost
    /// O(rows) instead of O(rows × cols).
    key: u64,
    /// Rects produced by the last walk, relative to (pane_left, row_top).
    rects: Vec<Rect>,
    /// `true` once this row contained any non-blank glyph or non-default
    /// attribute since last reset. Rows that are still blank skip TextArea
    /// submission entirely — empty rows aren't worth the prepare-time cost.
    has_content: bool,
}

fn estimate_cell_width(fs: &mut FontSystem, font_size: f32, line_height: f32, family: &str) -> f32 {
    let mut probe = Buffer::new(fs, Metrics::new(font_size, line_height));
    probe.set_size(fs, Some(2048.0), Some(line_height));
    probe.set_text(
        fs,
        "MMMMMMMMMM",
        Attrs::new().family(fam(family)),
        Shaping::Basic,
    );
    probe.shape_until_scroll(fs, false);
    let mut max_w: f32 = 0.0;
    for run in probe.layout_runs() {
        max_w = max_w.max(run.line_w);
    }
    let advance = if max_w > 0.0 {
        max_w / 10.0
    } else {
        font_size * 0.6
    };
    tracing::info!(
        font_size,
        line_height,
        cell_width = advance,
        "renderer metrics"
    );
    advance
}

/// Emit the rects for one cell's underline in the requested style.
/// Everything is built from axis-aligned quads (the only primitive the
/// solid pipeline has), so curly is a square wave and dotted is a row of
/// short dashes. A free function so it can run while the renderer's
/// per-pane state is mutably borrowed.
#[allow(clippy::too_many_arguments)]
fn push_underline(
    rects: &mut Vec<Rect>,
    scale_factor: f32,
    line_height: f32,
    style: ply_term::UnderlineStyle,
    cell_x: f32,
    cell_y: f32,
    cell_w: f32,
    color: [u8; 3],
) {
    use ply_term::UnderlineStyle as U;
    let t = scale_factor.max(1.0).round();
    let base = cell_y + line_height - t;
    let mut bar = |x: f32, y: f32, w: f32, h: f32| {
        rects.push(Rect {
            x,
            y,
            w,
            h,
            color,
            ..Default::default()
        });
    };
    match style {
        U::None => {}
        U::Single => bar(cell_x, base, cell_w, t),
        U::Double => {
            bar(cell_x, base - 2.0 * t, cell_w, t);
            bar(cell_x, base, cell_w, t);
        }
        U::Dashed => bar(cell_x, base, (cell_w * 0.6).round(), t),
        U::Dotted => {
            let dot = t.max(1.0);
            let mut x = cell_x;
            while x < cell_x + cell_w - dot * 0.5 {
                bar(x, base, dot, t);
                x += dot * 2.0;
            }
        }
        U::Curly => {
            // Square-wave approximation: alternate high / low segments,
            // four per cell, joined by tiny risers so it reads as a
            // continuous squiggle at normal sizes.
            let seg = (cell_w / 4.0).max(1.0);
            let hi = base - t;
            for i in 0..4 {
                let x = cell_x + seg * i as f32;
                let y = if i % 2 == 0 { hi } else { base };
                bar(x, y, seg.ceil(), t);
                bar(x, hi, t, 2.0 * t);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_surface_format_is_bgra_where_offered_and_rgba_where_only_that_is() {
        use TextureFormat::*;
        // Vulkan and Metal: what ply always used.
        let vk = [Bgra8UnormSrgb, Bgra8Unorm, Rgba8UnormSrgb, Rgba8Unorm];
        assert_eq!(pick_surface_format(&vk, false), Bgra8UnormSrgb);
        assert_eq!(pick_surface_format(&vk, true), Bgra8Unorm);
        // An OpenGL surface with RGBA only.
        let gl = [Rgba8Unorm, Rgba8UnormSrgb];
        assert_eq!(pick_surface_format(&gl, false), Rgba8UnormSrgb);
        assert_eq!(pick_surface_format(&gl, true), Rgba8Unorm);
        // Nothing known offered: the old choice, for wgpu to refuse loudly.
        assert_eq!(pick_surface_format(&[Rgba16Float], false), Bgra8UnormSrgb);
    }

    /// The font each glyph of `text` lands on, per style, shaped the way
    /// rows are (`Shaping::Advanced` so fallback runs per glyph).
    fn glyph_fonts(fs: &mut FontSystem, family: &str, text: &str) -> Vec<(char, fontdb::ID)> {
        let base = Attrs::new().family(fam(family));
        let mut out = Vec::new();
        for attrs in [base, base.weight(Weight::BOLD), base.style(Style::Italic)] {
            let mut buf = Buffer::new(fs, Metrics::new(14.0, 18.0));
            buf.set_size(fs, Some(4096.0), Some(18.0));
            buf.set_text(fs, text, attrs, Shaping::Advanced);
            buf.shape_until_scroll(fs, false);
            for run in buf.layout_runs() {
                for g in run.glyphs {
                    out.push((text[g.start..].chars().next().unwrap_or(' '), g.font_id));
                }
            }
        }
        out
    }

    #[test]
    fn named_family_db_clears_monospace_and_keeps_face_ids() {
        // A named family must not make every FontSystem load every
        // monospaced face (that was ~2.4 GB with Iosevka installed), and
        // both variants must hand out identical IDs: glyph caches and the
        // per-worker systems key on them.
        let mut base = new_font_db();
        base.load_system_fonts();
        assert!(
            base.faces().any(|f| f.monospaced),
            "no monospaced faces to test with"
        );
        let named = font_db_variant(&base, true);
        let generic = font_db_variant(&base, false);
        assert!(!named.faces().any(|f| f.monospaced));
        let ids = |db: &fontdb::Database| db.faces().map(|f| f.id).collect::<Vec<_>>();
        assert_eq!(ids(&named), ids(&generic));
        let flags = |db: &fontdb::Database| db.faces().map(|f| f.monospaced).collect::<Vec<_>>();
        assert_eq!(flags(&generic), flags(&base));
        let names = |db: &fontdb::Database| {
            db.faces()
                .map(|f| f.post_script_name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&named), names(&base));
    }

    #[test]
    fn named_family_db_shapes_with_the_same_fonts() {
        // Clearing `monospaced` is only safe because cosmic-text reads it
        // for `Family::Monospace` fallback alone. Prove it: every glyph,
        // fallback ones included, comes from the same face either way.
        let mut base = new_font_db();
        base.load_system_fonts();
        let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".into());
        let mut before =
            FontSystem::new_with_locale_and_db(locale.clone(), font_db_variant(&base, false));
        let mut after = FontSystem::new_with_locale_and_db(locale, font_db_variant(&base, true));
        let text = "ls -la → ✓ ✗ λ≠∞ 漢字 かな 한글 😀 ⠿ ─│┼ ░▒▓ ";
        let family = "Menlo";
        let want = glyph_fonts(&mut before, family, text);
        let faces: std::collections::HashSet<_> = want.iter().map(|(_, id)| *id).collect();
        assert!(faces.len() > 2, "text should exercise fallback: {want:?}");
        assert_eq!(glyph_fonts(&mut after, family, text), want);
    }

    #[test]
    fn build_row_spans_assigns_each_basic_ansi_word_its_own_color() {
        // The screenshot bug: every word in
        // `echo -e "\033[31mRED  \033[32mGREEN  \033[33mYELLOW  \033[34mBLUE  \033[35mMAGENTA  \033[36mCYAN  \033[0m"`
        // rendered in shades of #ff5555. The renderer now splits spans on
        // whitespace/visible transitions (so Basic shaping doesn't see a
        // colored span with trailing whitespace, which it mis-shapes); we
        // assert here that each WORD lands in its own colored span keyed
        // to the correct Dracula palette entry. The trailing-space spans
        // following each word can carry any colour; they're invisible.
        let theme = ThemeColors::default();
        let mut t = ply_term::Term::new(1, 50);
        t.feed(b"\x1b[31mRED  \x1b[32mGREEN  \x1b[33mYELLOW  \x1b[34mBLUE  \x1b[35mMAGENTA  \x1b[36mCYAN  \x1b[0m");
        let (text, spans, _cells) = build_row_spans(&t, 0, &theme);
        let visible_words: Vec<_> = spans
            .iter()
            .map(|s| (text[s.range.clone()].to_string(), s.color))
            .filter(|(t, _)| !t.trim().is_empty())
            .collect();
        let want = [
            ("RED".to_string(), theme.ansi[1]),
            ("GREEN".to_string(), theme.ansi[2]),
            ("YELLOW".to_string(), theme.ansi[3]),
            ("BLUE".to_string(), theme.ansi[4]),
            ("MAGENTA".to_string(), theme.ansi[5]),
            ("CYAN".to_string(), theme.ansi[6]),
        ];
        assert_eq!(visible_words.len(), want.len(), "spans = {visible_words:?}");
        for (i, (got, exp)) in visible_words.iter().zip(want.iter()).enumerate() {
            assert_eq!(got, exp, "span #{i} mismatch");
        }
    }

    #[test]
    fn picker_lists_only_fonts_that_draw_text() {
        // macOS ships `GB18030 Bitmap`, monospaced with no outlines: the
        // picker previewed it as the family after Courier New and the
        // window turned to unreadable blocks.
        let families = monospace_families();
        assert!(families.contains(&SNAP_FAMILY.to_string()), "{families:?}");
        assert!(
            !families.iter().any(|f| f.contains("Bitmap")),
            "{families:?}"
        );
        assert!(family_usable(SNAP_FAMILY));
        assert!(!family_usable("GB18030 Bitmap"));
        assert!(!family_usable("Ply No Such Family"));
    }

    #[test]
    fn family_without_upright_face_falls_back_to_monospace() {
        assert_eq!(installed_family(""), "");
        assert_eq!(installed_family(SNAP_FAMILY), SNAP_FAMILY);
        assert_eq!(installed_family("Ply No Such Family"), "");
    }

    #[test]
    fn italic_cells_stay_in_a_family_that_has_no_italic_face() {
        // Monaco ships with macOS as a single upright face. Asking it for
        // `Style::Italic` matched nothing, so an italic run (Copilot's
        // "thinking" status, kludge's search prompt) shaped in a
        // proportional sans while the rest of the row stayed monospace.
        const FAMILY: &str = "Monaco";
        if !family_usable(FAMILY) {
            eprintln!("skipped: {FAMILY} is not installed");
            return;
        }
        assert_eq!(italic_style(FAMILY), Style::Normal);
        assert_eq!(italic_style(SNAP_FAMILY), Style::Italic);
        assert_eq!(italic_style(""), Style::Italic);

        let mut fs = font_db(FAMILY).font_system();
        let shaper = RowShaper {
            family: FAMILY,
            slant: italic_style(FAMILY),
            default_color: [255, 255, 255],
            cell_width: estimate_cell_width(&mut fs, SNAP_FONT, SNAP_LINE, FAMILY),
            font_size: SNAP_FONT,
            line_height: SNAP_LINE,
            snap: false,
        };
        let mut t = ply_term::Term::new(1, 20);
        t.feed(b"\x1b[3mthinking\x1b[0m done");
        let (text, spans, cells) = build_row_spans(&t, 0, &ThemeColors::default());
        assert!(spans.iter().any(|s| s.italic), "{spans:?}");
        let mut buf = Buffer::new(&mut fs, Metrics::new(SNAP_FONT, SNAP_LINE));
        shaper.shape(&mut fs, &mut buf, &text, &spans, &cells);
        let strays: Vec<String> = buf
            .layout_runs()
            .flat_map(|r| r.glyphs.iter())
            .filter(|g| {
                !fs.db()
                    .face(g.font_id)
                    .is_some_and(|f| f.families.iter().any(|(n, _)| n == FAMILY))
            })
            .map(|g| {
                let name = fs
                    .db()
                    .face(g.font_id)
                    .map(|f| f.post_script_name.clone())
                    .unwrap_or_default();
                format!("{:?} in {name}", &text[g.start..g.end])
            })
            .collect();
        assert!(strays.is_empty(), "glyphs outside {FAMILY}: {strays:?}");
    }

    #[test]
    fn snapped_row_keeps_its_glyphs_when_they_outgrow_the_line() {
        // A proportional face (what a half-installed family degraded to)
        // misfits every cell. Scaled up to 2.5×, the glyphs' ascent
        // exceeded the 18 px row and cosmic-text culled the layout run:
        // a pane with no text at all.
        const FAMILY: &str = "Helvetica";
        let mut fs = font_db(FAMILY).font_system();
        let shaper = RowShaper {
            family: FAMILY,
            slant: italic_style(FAMILY),
            default_color: [255, 255, 255],
            cell_width: 12.0,
            font_size: 14.0,
            line_height: 18.0,
            snap: true,
        };
        let mut t = ply_term::Term::new(1, 12);
        t.feed(b"Hello world");
        let (buf, stats, _) = shape_term_row(&mut fs, &t, &shaper);
        assert!(stats.misfits > 0, "{stats:?}");
        let drawn = buf.layout_runs().flat_map(|r| r.glyphs.iter()).count();
        assert_eq!(drawn, 12);
    }

    /// A monospace family the platform ships: Menlo on macOS, DejaVu Sans
    /// Mono on Linux (nearly every desktop has it; Menlo, asked for there,
    /// fell back to a proportional sans and four tests failed on it).
    #[cfg(target_os = "macos")]
    const SNAP_FAMILY: &str = "Menlo";
    #[cfg(not(target_os = "macos"))]
    const SNAP_FAMILY: &str = "DejaVu Sans Mono";
    const SNAP_FONT: f32 = 26.0;
    const SNAP_LINE: f32 = 32.0;

    fn snap_shaper(fs: &mut FontSystem, snap: bool) -> RowShaper<'static> {
        RowShaper {
            family: SNAP_FAMILY,
            slant: italic_style(SNAP_FAMILY),
            default_color: [255, 255, 255],
            cell_width: estimate_cell_width(fs, SNAP_FONT, SNAP_LINE, SNAP_FAMILY),
            font_size: SNAP_FONT,
            line_height: SNAP_LINE,
            snap,
        }
    }

    /// Shape row 0 of `term` the way the renderer does.
    fn shape_term_row(
        fs: &mut FontSystem,
        term: &ply_term::Term,
        shaper: &RowShaper,
    ) -> (Buffer, RowShapeStats, Vec<CellRange>) {
        let (text, spans, cells) = build_row_spans(term, 0, &ThemeColors::default());
        let mut buf = Buffer::new(fs, Metrics::new(shaper.font_size, shaper.line_height));
        buf.set_size(fs, Some(8192.0), Some(shaper.line_height));
        let stats = shaper.shape(fs, &mut buf, &text, &spans, &cells);
        (buf, stats, cells)
    }

    /// Grid column where the cell holding byte `at` starts.
    fn col_of(cells: &[CellRange], at: usize) -> usize {
        cells
            .iter()
            .take_while(|c| (c.end as usize) <= at)
            .map(|c| c.cols as usize)
            .sum()
    }

    /// Every glyph whose x isn't within half a pixel of its cell's left edge.
    fn off_grid(buf: &Buffer, cells: &[CellRange], cell_width: f32) -> Vec<(usize, f32, f32)> {
        buf.layout_runs()
            .flat_map(|r| r.glyphs.iter())
            .filter_map(|g| {
                let want = col_of(cells, g.start) as f32 * cell_width;
                ((g.x - want).abs() > 0.5).then_some((g.start, g.x, want))
            })
            .collect()
    }

    fn face_names(fs: &FontSystem, buf: &Buffer, text: &str) -> Vec<(char, String)> {
        buf.layout_runs()
            .flat_map(|r| r.glyphs.iter())
            .map(|g| {
                let name = fs
                    .db()
                    .face(g.font_id)
                    .map(|f| f.post_script_name.clone())
                    .unwrap_or_default();
                (text[g.start..].chars().next().unwrap_or(' '), name)
            })
            .collect()
    }

    #[test]
    fn misfit_glyphs_land_on_their_cells() {
        // `…` `▾` `⎇` `·` come from proportional fallback fonts whose
        // advances aren't a cell: unsnapped, every glyph after the first
        // one drifts off the grid the bg rects and cursor are drawn on.
        let mut fs = font_db(SNAP_FAMILY).font_system();
        let line = "a\u{2026}b\u{25be}c\u{2387}d \u{b7}e";
        let mut t = ply_term::Term::new(1, 12);
        t.feed(line.as_bytes());

        let raw = snap_shaper(&mut fs, false);
        let (buf, _, cells) = shape_term_row(&mut fs, &t, &raw);
        let first = measure_misfits(&buf, &cells, raw.cell_width);
        let (text, _, _) = build_row_spans(&t, 0, &ThemeColors::default());
        let fonts = face_names(&fs, &buf, &text);
        eprintln!("cell_width {} fonts {fonts:?}", raw.cell_width);
        if first.is_empty() {
            eprintln!("every glyph already fits its cell here; nothing to prove");
            return;
        }
        let drift = off_grid(&buf, &cells, raw.cell_width);
        eprintln!("unsnapped misfits {first:?}, drift (byte, x, want) {drift:?}");
        assert!(!drift.is_empty(), "misfits {first:?} but nothing drifted");
        let raw_line_y = buf.layout_runs().next().map(|r| r.line_y);

        let snapped = snap_shaper(&mut fs, true);
        let (buf, stats, cells) = shape_term_row(&mut fs, &t, &snapped);
        assert_eq!(stats.misfits, first.len());
        assert_eq!(stats.still_off, 0, "{stats:?}");
        let off = off_grid(&buf, &cells, snapped.cell_width);
        assert!(
            off.is_empty(),
            "glyphs off the grid (byte, x, want): {off:?}"
        );
        let line_y = buf.layout_runs().next().map(|r| r.line_y);
        eprintln!("baseline unsnapped {raw_line_y:?} snapped {line_y:?}");
    }

    #[test]
    fn ascii_rows_take_no_second_pass() {
        let mut fs = font_db(SNAP_FAMILY).font_system();
        let shaper = snap_shaper(&mut fs, true);
        let mut t = ply_term::Term::new(1, 30);
        t.feed(b"fn main() { let x = 1; }");
        let (buf, stats, cells) = shape_term_row(&mut fs, &t, &shaper);
        assert_eq!(stats, RowShapeStats::default());
        assert!(measure_misfits(&buf, &cells, shaper.cell_width).is_empty());
    }

    #[test]
    fn wide_cells_expect_two_columns() {
        // Measured against the glyph's own advance so the test holds on
        // any CJK fallback: two columns of half its width fit exactly,
        // one column of it does not.
        let mut fs = font_db(SNAP_FAMILY).font_system();
        let shaper = snap_shaper(&mut fs, true);
        let text = "\u{6f22}";
        let spans = [SpanEntry {
            range: 0..text.len(),
            color: [255, 255, 255],
            bold: false,
            italic: false,
        }];
        let wide = [CellRange {
            start: 0,
            end: text.len() as u32,
            cols: 2,
        }];
        let mut buf = Buffer::new(&mut fs, Metrics::new(SNAP_FONT, SNAP_LINE));
        buf.set_size(&mut fs, Some(8192.0), Some(SNAP_LINE));
        RowShaper {
            snap: false,
            ..shaper
        }
        .shape(&mut fs, &mut buf, text, &spans, &wide);
        let w: f32 = buf
            .layout_runs()
            .flat_map(|r| r.glyphs.iter())
            .map(|g| g.w)
            .sum();
        assert!(w > 0.0);
        assert!(measure_misfits(&buf, &wide, w / 2.0).is_empty());
        let narrow = [CellRange { cols: 1, ..wide[0] }];
        assert_eq!(measure_misfits(&buf, &narrow, w / 2.0).len(), 1);
    }

    /// Shaping cost of a 200-column row: ASCII, the same row with ten
    /// misfit glyphs unsnapped, and snapped. `cargo test -p ply-gui
    /// --release glyph_snap_cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn glyph_snap_cost() {
        let mut fs = font_db(SNAP_FAMILY).font_system();
        let ascii: String = "abcdefghij".repeat(20);
        // Ten `⎇` (a fallback glyph two-thirds too wide in Menlo) in the
        // first ten groups; the rest ASCII.
        let misfit: String = (0..20)
            .map(|i| {
                if i < 10 {
                    "abcdefghi\u{2387}"
                } else {
                    "abcdefghij"
                }
            })
            .collect();
        for (label, line, snap) in [
            ("ascii, snap off", &ascii, false),
            ("ascii, snap on", &ascii, true),
            ("10 misfits, snap off", &misfit, false),
            ("10 misfits, snap on", &misfit, true),
        ] {
            let shaper = snap_shaper(&mut fs, snap);
            let mut t = ply_term::Term::new(1, 200);
            t.feed(line.as_bytes());
            let (text, spans, cells) = build_row_spans(&t, 0, &ThemeColors::default());
            let mut buf = Buffer::new(&mut fs, Metrics::new(SNAP_FONT, SNAP_LINE));
            buf.set_size(&mut fs, Some(8192.0), Some(SNAP_LINE));
            let mut stats = RowShapeStats::default();
            for _ in 0..20 {
                stats = shaper.shape(&mut fs, &mut buf, &text, &spans, &cells);
            }
            let iters = 500;
            let t0 = std::time::Instant::now();
            for _ in 0..iters {
                stats = shaper.shape(&mut fs, &mut buf, &text, &spans, &cells);
            }
            let us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
            eprintln!("{label:>22}: {us:7.1} us/row  {stats:?}");
        }
    }
}

/// The ⌘? card as text, without a window: `compose_help` over the help
/// the live ply preset builds.
#[cfg(test)]
mod help_card_tests {
    use super::*;
    use crate::help::{HelpView, build, view};
    use crate::keymap::Keymap;

    /// The card for `v`, at the overlay's widest (110 columns less the
    /// padding), `rows` of body.
    fn card(v: &HelpView, query: &str, rows: usize) -> HelpText {
        let cats: Vec<HelpCategory> = v.categories.iter().map(HelpCategory::of).collect();
        let body: Vec<HelpRow> = v
            .rows
            .iter()
            .map(|r| HelpRow::of(r, v, !query.is_empty()))
            .collect();
        let h = HelpOverlay {
            query,
            categories: &cats,
            selected: v.selected,
            rows: &body,
            total: v.total,
            scroll: 0,
            cursor: 0,
        };
        compose_help(&h, 106, rows, 0)
    }

    fn lines(t: &HelpText) -> Vec<String> {
        t.text
            .split('\n')
            .map(|l| l.trim_end().to_string())
            .collect()
    }

    /// The span style at the first `needle`.
    fn style_at(t: &HelpText, needle: &str) -> u8 {
        let at = t.text.find(needle).unwrap();
        t.spans.iter().find(|(r, _)| r.contains(&at)).unwrap().1
    }

    #[test]
    fn the_card_opens_on_what_you_can_type() {
        let help = build(&Keymap::preset("ply"));
        let mut m = ply_finder::Finder::new();
        let v = view(&help, "", 0, &mut m);
        let t = card(&v, "", 26);
        let l = lines(&t);
        assert!(l[0].starts_with("plyterm help"), "{}", l[0]);
        assert!(l[0].ends_with(&format!("{} entries", v.total)), "{}", l[0]);
        // The categories down the side: sections, their groups indented.
        assert!(l[3].starts_with(" Type "), "{}", l[3]);
        assert!(l[4].starts_with("   palette commands  cmd+:"), "{}", l[4]);
        assert!(
            l.iter()
                .any(|s| s.starts_with(" Shared keys (leader: cmd)"))
        );
        assert!(l.iter().any(|s| s.starts_with("   panes  cmd+p")));
        // The first body row is the palette, its chords in the key style.
        assert!(l[3].contains("│ cmd+:, cmd+;  "), "{}", l[3]);
        assert!(l[3].contains("the palette: type a command"), "{}", l[3]);
        assert_eq!(style_at(&t, "cmd+:, cmd+;"), 0);
        // The selected category is drawn selected.
        assert_eq!(style_at(&t, "Type"), 6);
        assert!(l.last().unwrap().contains("Esc close"));
    }

    #[test]
    fn a_long_chord_list_wraps_between_chords() {
        assert_eq!(
            wrap_keys("cmd+h/j/k/l, cmd+shift+left/down/up/right", 33),
            ["cmd+h/j/k/l,", "cmd+shift+left/down/up/right"]
        );
        assert_eq!(wrap_keys("cmd+d", 33), ["cmd+d"]);
        assert_eq!(
            wrap_keys("diff [staged|<rev>|<a> <b>|<file.patch>]", 20),
            ["diff [staged|<rev>|", "<a> <b>|", "<file.patch>]"]
        );
        // The shared keys' focus row reads whole in the card.
        let help = build(&Keymap::preset("ply"));
        let mut m = ply_finder::Finder::new();
        let shared = view(&help, "", 0, &mut m)
            .categories
            .iter()
            .position(|c| c.title.starts_with("Shared keys"))
            .unwrap();
        let t = card(&view(&help, "", shared, &mut m), "", 26);
        assert!(
            t.text.contains("cmd+shift+left/down/up/right"),
            "{}",
            t.text
        );
    }

    #[test]
    fn a_query_lists_hits_from_every_category_tagged() {
        let help = build(&Keymap::preset("ply"));
        let mut m = ply_finder::Finder::new();
        let v = view(&help, "split", 0, &mut m);
        let t = card(&v, "split", 26);
        let l = lines(&t);
        assert!(l[1].contains("split▏"), "{}", l[1]);
        // The first hit is expanded under a ▸, with its category on the
        // right; Esc clears the query first.
        assert!(l[3].contains("│ ▸ "), "{}", l[3]);
        assert!(l.iter().any(|s| s.ends_with("panes  cmd+p")), "{l:#?}");
        assert!(l.last().unwrap().contains("Esc clear"));
        assert_eq!(style_at(&t, "split▏"), 4);
    }

    /// The text picture of the whole help, one card per category (and
    /// one filtered), written where `KLUG_HELP_PICTURES` says for review.
    #[test]
    fn help_pictures() {
        let help = build(&Keymap::preset("ply"));
        let mut m = ply_finder::Finder::new();
        let n = view(&help, "", 0, &mut m).categories.len();
        let mut all = String::new();
        for c in 0..n {
            let v = view(&help, "", c, &mut m);
            // Just tall enough that nothing scrolls: a one-row card's
            // scroll bound says how many body lines there are.
            let body = card(&v, "", 1).max_scroll + 1;
            for l in card(&v, "", body.max(n)).text.lines() {
                all.push_str(l.trim_end());
                all.push('\n');
            }
            all.push('\n');
        }
        let v = view(&help, "tab next", 0, &mut m);
        let filtered = card(&v, "tab next", 26).text;
        assert!(all.contains("Ply keys"));
        assert!(filtered.contains("next / previous tab"));
        if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("ply.txt"), all).unwrap();
            let filtered: Vec<&str> = filtered.lines().map(str::trim_end).collect();
            std::fs::write(dir.join("ply-filtered.txt"), filtered.join("\n") + "\n").unwrap();
        }
    }
}
