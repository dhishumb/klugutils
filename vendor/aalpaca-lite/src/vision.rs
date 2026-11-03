//! KLUDGE-MOVED: the two items of upstream's `vision/mod.rs` the Metal
//! prompt prefill names (`ImageSpan`, `snap_out_of_spans`), verbatim. The
//! vision tower itself is cut: kludge's prompts are text, so every span
//! list it passes is empty.

use std::sync::Arc;

/// One image's run of soft positions in a prompt, and the projector's
/// rows for it.
#[derive(Debug, Clone)]
pub struct ImageSpan {
    pub start: usize,
    pub len: usize,
    pub rows: Arc<Vec<f32>>,
}

impl ImageSpan {
    pub fn end(&self) -> usize {
        self.start + self.len
    }
}

/// `pos` moved back to the start of the image span it falls strictly
/// inside, so a restore or a chunk boundary never splits an image.
pub fn snap_out_of_spans(spans: &[(usize, usize)], pos: usize) -> usize {
    for &(s, e) in spans {
        if s < pos && pos < e {
            return s;
        }
    }
    pos
}
