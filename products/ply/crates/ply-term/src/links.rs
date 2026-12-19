// The OSC 8 hyperlink table: every target a pane printed that some cell
// may still point at. Cells hold an index into it (`Cell::link`), so it
// can't simply be truncated: an index left pointing at a later entry would
// make a click open a different link than the one printed. Instead it is
// bounded and garbage-collected: `Term` marks every index a cell or a
// cursor still holds, and `compact` keeps exactly those, handing back the
// old-to-new map that `Term` applies to every holder in the same step.

use std::collections::HashMap;
use std::sync::Arc;

/// Longest target kept, in bytes. A longer one prints as plain text: a
/// link is never cut short, which would be a different link.
pub(crate) const LINK_URI_MAX: usize = 16 * 1024;
/// Most targets held at once. More than a full scrollback of one-link rows
/// (`ls --hyperlink` of a large folder) needs.
pub(crate) const LINKS_MAX: usize = 16 * 1024;
/// Most bytes of targets held at once.
pub(crate) const LINKS_MAX_BYTES: usize = 4 * 1024 * 1024;
/// The table's size at which the first collection runs; afterwards twice
/// what the last one kept, so collections stay rare however many links a
/// program prints.
const GC_FIRST: usize = 1024;
/// While the cells still hold a full table, a new target is refused rather
/// than collected for on every one: this many are refused before the next
/// try (by then the oldest rows have usually scrolled away).
const REGC_AFTER: usize = LINKS_MAX / 4;

#[derive(Default)]
pub(crate) struct Links {
    uris: Vec<Arc<str>>,
    index: HashMap<Arc<str>, u32>,
    bytes: usize,
    gc_at: usize,
    /// The last collection kept a full table, and how many new targets
    /// have been refused since.
    full: bool,
    refused: usize,
}

impl Links {
    pub(crate) fn get(&self, id: u32) -> Option<&str> {
        self.uris.get(id as usize).map(|u| &**u)
    }

    pub(crate) fn len(&self) -> usize {
        self.uris.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.uris.is_empty()
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// The index of a target already held.
    pub(crate) fn find(&self, uri: &str) -> Option<u32> {
        self.index.get(uri).copied()
    }

    /// Whether adding `uri` (not held yet) should collect first.
    pub(crate) fn wants_gc(&self, uri: &str) -> bool {
        let gc_at = if self.gc_at == 0 {
            GC_FIRST
        } else {
            self.gc_at
        };
        let over = self.uris.len() >= gc_at || self.bytes + uri.len() > LINKS_MAX_BYTES;
        over && (!self.full || self.refused >= REGC_AFTER)
    }

    /// Hold `uri` and return its index, or `None` when the table is full
    /// (it then prints as plain text).
    pub(crate) fn push(&mut self, uri: &str) -> Option<u32> {
        if uri.len() > LINK_URI_MAX
            || self.uris.len() >= LINKS_MAX
            || self.bytes + uri.len() > LINKS_MAX_BYTES
        {
            self.refused += 1;
            return None;
        }
        let id = self.uris.len() as u32;
        let u: Arc<str> = Arc::from(uri);
        self.bytes += u.len();
        self.index.insert(u.clone(), id);
        self.uris.push(u);
        Some(id)
    }

    /// Keep exactly the targets `used` marks, in order, and return each
    /// old index's new one (`None` for one dropped). Every holder of an
    /// index must be rewritten through the map before the table is read
    /// again.
    pub(crate) fn compact(&mut self, used: &[bool]) -> Vec<Option<u32>> {
        let mut map = vec![None; self.uris.len()];
        let mut kept: Vec<Arc<str>> = Vec::new();
        for (old, u) in self.uris.drain(..).enumerate() {
            if used.get(old).copied().unwrap_or(false) {
                map[old] = Some(kept.len() as u32);
                kept.push(u);
            }
        }
        self.index = kept
            .iter()
            .enumerate()
            .map(|(i, u)| (u.clone(), i as u32))
            .collect();
        self.bytes = kept.iter().map(|u| u.len()).sum();
        self.uris = kept;
        self.uris.shrink_to_fit();
        self.index.shrink_to_fit();
        self.gc_at = (2 * self.uris.len()).clamp(GC_FIRST, LINKS_MAX);
        // So nearly full that the next collection would come at once, and
        // again after it: wait for `REGC_AFTER` refusals instead.
        self.full = LINKS_MAX - self.uris.len() < REGC_AFTER
            || LINKS_MAX_BYTES - self.bytes < LINKS_MAX_BYTES / 4;
        self.refused = 0;
        map
    }
}
