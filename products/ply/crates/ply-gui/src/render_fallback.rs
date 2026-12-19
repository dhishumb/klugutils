//! Which font each non-ASCII grapheme is shaped with, decided once per
//! process instead of by cosmic-text on every reshape.
//!
//! cosmic-text 0.12 looks for a glyph its span's font lacks in the
//! family's faces, a script list and a short common list, and only
//! among faces of the span's exact style and weight. When none of those
//! has it, it walks *every* installed face of that style, loading each
//! into the `FontSystem`'s font cache for good (rustybuzz tables and
//! all) and shaping the run with it. That happens for a codepoint no
//! font has (a Nerd Font icon with a plain Iosevka, an unassigned
//! character), and for one only an upright or regular face has asked
//! for in bold or italic (a bold emoji, italic CJK). Every rayon worker
//! has its own `FontSystem`, so one such cell cost each of them 10–85 MB
//! of heap that was never read again, about 650 MB across ten workers,
//! and 20–40 ms of shaping every time its row changed: a window open for
//! days sat near 900 MB and used CPU while the user typed.
//!
//! So a cluster is resolved here once, with a scratch `FontSystem` that
//! is thrown away after a walk, and rows and overlays name the face that
//! has it outright (`Pick::Face`): cosmic-text then finds it on its
//! first try. A cluster no installed font has is drawn as U+FFFD
//! (`Pick::Replace`), which is what such a cell showed anyway (a box),
//! minus the walk.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

use glyphon::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Stretch, Style, Weight, fontdb,
};
use unicode_segmentation::UnicodeSegmentation;

/// A face named outright: what `Attrs` must say for cosmic-text's first
/// match to be exactly this face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Pin {
    family: &'static str,
    weight: Weight,
    style: Style,
    stretch: Stretch,
}

impl Pin {
    pub(super) fn apply<'a>(self, attrs: Attrs<'a>) -> Attrs<'a> {
        attrs
            .family(Family::Name(self.family))
            .weight(self.weight)
            .style(self.style)
            .stretch(self.stretch)
    }
}

/// What a grapheme cluster is shaped with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Pick {
    /// The span's own font has it.
    Own,
    /// Another face has it.
    Face(Pin),
    /// No installed font has it: draw this instead, with this face.
    Replace(&'static str, Option<Pin>),
}

impl Pick {
    /// The attrs to shape the cluster with.
    pub(super) fn attrs<'a>(self, attrs: Attrs<'a>) -> Attrs<'a> {
        match self {
            Pick::Own | Pick::Replace(_, None) => attrs,
            Pick::Face(pin) | Pick::Replace(_, Some(pin)) => pin.apply(attrs),
        }
    }
}

/// Everything about a span's attrs that picks a font: family, weight,
/// style, stretch. Colour and metrics don't.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct StyleKey {
    family: u64,
    weight: u16,
    style: u8,
    stretch: u16,
}

impl StyleKey {
    fn of(a: &Attrs) -> Self {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match a.family {
            Family::Name(n) => n.hash(&mut h),
            Family::Serif => 1u8.hash(&mut h),
            Family::SansSerif => 2u8.hash(&mut h),
            Family::Cursive => 3u8.hash(&mut h),
            Family::Fantasy => 4u8.hash(&mut h),
            Family::Monospace => 5u8.hash(&mut h),
        }
        Self {
            family: h.finish(),
            weight: a.weight.0,
            style: match a.style {
                Style::Normal => 0,
                Style::Italic => 1,
                Style::Oblique => 2,
            },
            stretch: a.stretch.to_number(),
        }
    }

    /// Regular upright: cosmic-text's short lists are all regular
    /// upright faces, so a pick for anything else may have walked.
    fn regular(&self) -> bool {
        self.weight == Weight::NORMAL.0 && self.style == 0
    }
}

/// Whether `a` and `b` pick fonts alike (`StyleKey`'s fields).
fn same_style(a: &Attrs, b: &Attrs) -> bool {
    a.family == b.family && a.weight == b.weight && a.style == b.style && a.stretch == b.stretch
}

/// Distinct clusters remembered; past it the cache starts over. Each
/// entry is a few dozen bytes, and a terminal sees a few hundred.
const CACHE_MAX: usize = 16_384;

struct Cache {
    /// `FONT_DB_GENERATION` the picks were made against: face IDs and
    /// families can change with it.
    generation: u64,
    /// Each pick and when it was last asked for (`age::stamp`).
    picks: HashMap<StyleKey, HashMap<Box<str>, (Pick, AtomicU64)>>,
    len: usize,
}

static CACHE: RwLock<Option<Cache>> = RwLock::new(None);

/// The scratch `FontSystem` picks are resolved with, the generation it
/// was built for, and when it last resolved one. One at a time: a
/// worker that finds the lock taken waits, then usually finds its
/// clusters already cached.
static RESOLVER: Mutex<Option<(u64, FontSystem, Instant)>> = Mutex::new(None);

/// Family names handed out by `Pin`, each leaked once (one per face
/// family that ever lends a glyph: a few dozen at most).
static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

fn intern(name: &str) -> &'static str {
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = names.iter().find(|n| **n == name) {
        return n;
    }
    let n: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.push(n);
    n
}

/// Whether `cluster` needs a pick at all. ASCII is the configured
/// family's (`family_usable` insists on it), or a common fallback's at
/// worst.
pub(super) fn needs_pick(cluster: &str) -> bool {
    !cluster.is_ascii()
}

/// The pick for each `(cluster, attrs)`, resolving the ones not seen
/// before.
pub(super) fn picks(queries: &[(&str, Attrs)]) -> Vec<Pick> {
    picks_at(queries, Instant::now())
}

/// `picks` at `now` (tests move the clock).
pub(super) fn picks_at(queries: &[(&str, Attrs)], now: Instant) -> Vec<Pick> {
    let used = crate::age::stamp(now);
    let generation = super::FONT_DB_GENERATION.load(std::sync::atomic::Ordering::SeqCst);
    let mut out = vec![None; queries.len()];
    let mut missing = Vec::new();
    {
        let cache = CACHE.read().unwrap_or_else(|e| e.into_inner());
        let cache = cache.as_ref().filter(|c| c.generation == generation);
        // A row's queries come in runs of one span's attrs: hash its
        // family once per run, not once per cell.
        let mut last: Option<(&Attrs, StyleKey)> = None;
        for (i, (cluster, attrs)) in queries.iter().enumerate() {
            let key = match last {
                Some((a, k)) if same_style(a, attrs) => k,
                _ => StyleKey::of(attrs),
            };
            last = Some((attrs, key));
            let hit = cache
                .and_then(|c| c.picks.get(&key))
                .and_then(|m| m.get(*cluster));
            match hit {
                Some((p, at)) => {
                    if at.load(Ordering::Relaxed) != used {
                        at.store(used, Ordering::Relaxed);
                    }
                    out[i] = Some(*p);
                }
                None => missing.push(i),
            }
        }
    }
    if !missing.is_empty() {
        let resolved = resolve(generation, now, missing.iter().map(|&i| queries[i]));
        for (i, p) in missing.into_iter().zip(resolved) {
            out[i] = Some(p);
        }
    }
    out.into_iter().map(|p| p.unwrap_or(Pick::Own)).collect()
}

fn resolve<'q>(
    generation: u64,
    now: Instant,
    queries: impl Iterator<Item = (&'q str, Attrs<'q>)>,
) -> Vec<Pick> {
    let Some(fonts) = super::FONT_DB
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    else {
        return queries.map(|_| Pick::Own).collect();
    };
    let lock = || RESOLVER.lock().unwrap_or_else(|e| e.into_inner());
    let mut slot = lock();
    if slot
        .as_ref()
        .is_some_and(|(g, _, _)| *g != fonts.generation)
    {
        *slot = None;
    }
    if slot.is_none() {
        // Built unlocked: a generic family's system loads its faces on
        // rayon, and this worker may run another row's reshape while it
        // waits, which would take the lock it already held.
        drop(slot);
        let fresh = fonts.font_system();
        slot = lock();
        if slot.as_ref().is_none_or(|(g, _, _)| *g != fonts.generation) {
            *slot = Some((fonts.generation, fresh, now));
        }
    }
    let Some((_, fs, used)) = slot.as_mut() else {
        return queries.map(|_| Pick::Own).collect();
    };
    *used = now;
    let mut own_faces: HashMap<StyleKey, Option<fontdb::ID>> = HashMap::new();
    let mut walked = false;
    let mut made = Vec::new();
    for (cluster, attrs) in queries {
        let key = StyleKey::of(&attrs);
        // Another worker may have resolved it while this one waited.
        let cached = CACHE
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|c| c.generation == generation)
            .and_then(|c| c.picks.get(&key))
            .and_then(|m| m.get(cluster))
            .map(|(p, _)| *p);
        let pick = match cached {
            Some(p) => p,
            None => {
                let own = *own_faces.entry(key).or_insert_with(|| own_face(fs, attrs));
                let p = resolve_one(fs, cluster, attrs, own);
                walked |= matches!(p, Pick::Replace(..))
                    || (matches!(p, Pick::Face(_)) && !key.regular());
                p
            }
        };
        made.push((key, cluster.to_owned(), pick));
    }
    // A walk loaded every face it passed: let them go with the system.
    if walked {
        *slot = None;
    }
    drop(slot);
    let mut cache = CACHE.write().unwrap_or_else(|e| e.into_inner());
    let c = match cache.as_mut() {
        Some(c) if c.generation == generation && c.len < CACHE_MAX => c,
        _ => cache.insert(Cache {
            generation,
            picks: HashMap::new(),
            len: 0,
        }),
    };
    let mut out = Vec::with_capacity(made.len());
    let used = crate::age::stamp(now);
    for (key, cluster, pick) in made {
        if c.picks
            .entry(key)
            .or_default()
            .insert(cluster.into_boxed_str(), (pick, AtomicU64::new(used)))
            .is_none()
        {
            c.len += 1;
        }
        out.push(pick);
    }
    out
}

/// Forget the picks nobody asked for in `age::UNUSED_FOR`, and the
/// resolver's font system when it resolved nothing in that time.
pub(super) fn sweep(now: Instant) {
    if let Some(c) = CACHE.write().unwrap_or_else(|e| e.into_inner()).as_mut() {
        for m in c.picks.values_mut() {
            m.retain(|_, (_, at)| !crate::age::stale_stamp(at.load(Ordering::Relaxed), now));
        }
        c.picks.retain(|_, m| !m.is_empty());
        c.len = c.picks.values().map(HashMap::len).sum();
    }
    let mut slot = RESOLVER.lock().unwrap_or_else(|e| e.into_inner());
    if slot
        .as_ref()
        .is_some_and(|(_, _, used)| crate::age::stale(*used, now))
    {
        *slot = None;
    }
}

/// Whether a pick for `cluster` in `attrs` is remembered.
#[cfg(test)]
pub(super) fn cached(cluster: &str, attrs: Attrs) -> bool {
    CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|c| c.picks.get(&StyleKey::of(&attrs)))
        .is_some_and(|m| m.contains_key(cluster))
}

/// `(font, glyph)` of every glyph `text` shapes to with `attrs`.
pub(super) fn shape(fs: &mut FontSystem, text: &str, attrs: Attrs) -> Vec<(fontdb::ID, u16)> {
    let mut buf = Buffer::new(fs, Metrics::new(16.0, 20.0));
    buf.set_size(fs, None, None);
    buf.set_text(fs, text, attrs, Shaping::Advanced);
    buf.shape_until_scroll(fs, false);
    buf.layout_runs()
        .flat_map(|run| run.glyphs.iter().map(|g| (g.font_id, g.glyph_id)))
        .collect()
}

/// The face `attrs` itself lands on.
fn own_face(fs: &mut FontSystem, attrs: Attrs) -> Option<fontdb::ID> {
    shape(fs, "M", attrs).first().map(|(f, _)| *f)
}

fn resolve_one(fs: &mut FontSystem, cluster: &str, attrs: Attrs, own: Option<fontdb::ID>) -> Pick {
    let unslanted = attrs.style(Style::Normal);
    let upright = attrs.weight(Weight::NORMAL).style(Style::Normal);
    let slanted = attrs.style != Style::Normal;
    let styled = attrs.weight != Weight::NORMAL || slanted;
    // A bold or italic cluster only an upright face has (CJK in italic,
    // say) is drawn upright, in its weight if some face has that: cosmic-
    // text only looks among faces of the asked style, and drew a box
    // after walking them all.
    let pick = |fs: &mut FontSystem, cluster| {
        face_for(fs, cluster, attrs, own)
            .or_else(|| {
                (slanted && attrs.weight != Weight::NORMAL)
                    .then(|| face_for(fs, cluster, unslanted, None))
                    .flatten()
            })
            .or_else(|| {
                styled
                    .then(|| face_for(fs, cluster, upright, None))
                    .flatten()
            })
    };
    match pick(fs, cluster) {
        Some(p) => p,
        None => match pick(fs, "\u{FFFD}") {
            Some(Pick::Face(pin)) => Pick::Replace("\u{FFFD}", Some(pin)),
            Some(_) => Pick::Replace("\u{FFFD}", None),
            None => Pick::Replace("?", None),
        },
    }
}

/// `Own` or `Face` for a cluster some installed font has with `attrs`;
/// `None` when none has all of it. With no `own`, always a `Face`.
fn face_for(
    fs: &mut FontSystem,
    cluster: &str,
    attrs: Attrs,
    own: Option<fontdb::ID>,
) -> Option<Pick> {
    let glyphs = shape(fs, cluster, attrs);
    if glyphs.iter().any(|(_, g)| *g == 0) {
        return None;
    }
    let lender = match glyphs.iter().find(|(f, _)| Some(*f) != own) {
        Some(&(f, _)) => f,
        None => return Some(Pick::Own),
    };
    let face = fs.db().face(lender)?;
    let family = face.families.first()?.0.clone();
    let pin = Pin {
        family: intern(&family),
        weight: face.weight,
        style: face.style,
        stretch: face.stretch,
    };
    // Named outright, the face must be cosmic-text's first match and
    // have every glyph, or naming it would walk all the same.
    let named = shape(fs, cluster, pin.apply(attrs));
    named
        .iter()
        .all(|(f, g)| *f == lender && *g != 0)
        .then_some(Pick::Face(pin))
}

/// `spans` with every non-ASCII cluster shaped as its pick says: runs
/// the span's font has stay borrowed and whole.
pub(super) fn pin_spans<'a>(
    spans: impl IntoIterator<Item = (&'a str, Attrs<'a>)>,
) -> Vec<(Cow<'a, str>, Attrs<'a>)> {
    let spans: Vec<(&'a str, Attrs<'a>)> = spans.into_iter().collect();
    let mut queries: Vec<(&str, Attrs)> = Vec::new();
    for (text, attrs) in &spans {
        if text.is_ascii() {
            continue;
        }
        for g in text.graphemes(true).filter(|g| needs_pick(g)) {
            queries.push((g, *attrs));
        }
    }
    if queries.is_empty() {
        return spans
            .into_iter()
            .map(|(t, a)| (Cow::Borrowed(t), a))
            .collect();
    }
    let mut picks = picks(&queries).into_iter();
    let mut out = Vec::with_capacity(spans.len());
    for (text, attrs) in spans {
        if text.is_ascii() {
            out.push((Cow::Borrowed(text), attrs));
            continue;
        }
        // Start of the stretch of the span's own font not yet pushed.
        let mut at = 0;
        for (i, g) in text.grapheme_indices(true) {
            if !needs_pick(g) {
                continue;
            }
            let pick = picks.next().unwrap_or(Pick::Own);
            if pick == Pick::Own {
                continue;
            }
            if i > at {
                out.push((Cow::Borrowed(&text[at..i]), attrs));
            }
            let shown = match pick {
                Pick::Replace(with, _) => Cow::Borrowed(with),
                _ => Cow::Borrowed(g),
            };
            out.push((shown, pick.attrs(attrs)));
            at = i + g.len();
        }
        if at < text.len() {
            out.push((Cow::Borrowed(&text[at..]), attrs));
        }
    }
    out
}
