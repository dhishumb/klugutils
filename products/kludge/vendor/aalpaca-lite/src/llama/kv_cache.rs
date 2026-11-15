//! Per-layer K/V cache for autoregressive Llama inference.
//!
//! Each layer is row-major `[rows, kv_dim]` with its own `kv_dim` (Gemma 4
//! mixes two head widths and KV head counts). A full layer has a row per
//! position (`rows == max_seq_len`); a sliding-window layer built by
//! [`KvCache::for_config`] keeps a ring of [`ring_capacity`] rows and
//! position `p` lives in row [`cache_row`]`(p, rows)`. The Metal path
//! addresses its rings through the same two functions, so the two compute
//! paths agree on where every position is.

use crate::EngineError;

use super::config::LlamaConfig;

/// Rows a sliding-window layer's ring needs: the `window` positions a
/// query attends, plus `slack` for the rows written before they are
/// read — a prefill chunk writes all of its K/V before its attention
/// runs, and a speculative round writes rows it may roll back — capped
/// at `max_seq` (a ring that never wraps is a plain cache).
pub fn ring_capacity(window: usize, max_seq: usize, slack: usize) -> usize {
    window.saturating_add(slack).min(max_seq).max(1)
}

/// The row holding position `pos` in a layer of `rows` rows: `pos % rows`,
/// which is `pos` itself for a full layer (`pos < rows == max_seq`).
#[inline]
pub fn cache_row(pos: usize, rows: usize) -> usize {
    pos % rows
}

pub struct KvCache {
    layers: Vec<LayerCache>,
    pub max_seq_len: usize,
    /// The widest layer's row width.
    pub kv_dim: usize,
}

struct LayerCache {
    k: Rows,
    v: Rows,
    kv_dim: usize,
    rows: usize,
}

/// KLUDGE-PATCH: one layer's K or V rows in an anonymous mapping instead
/// of a `Vec<f32>`. macOS's malloc caches freed large blocks, so a dropped
/// model's cache (1.9 GB at an 8k window for a 3B model) stayed charged
/// to the process; a mapping is handed back to the OS on drop. Zeroed on
/// creation and untouched pages cost nothing, as `vec![0.0; n]` (calloc).
enum Rows {
    Empty,
    Mapped(memmap2::MmapMut),
}

impl Rows {
    fn zeroed(n: usize) -> Self {
        if n == 0 {
            return Rows::Empty;
        }
        match memmap2::MmapMut::map_anon(n * std::mem::size_of::<f32>()) {
            Ok(m) => Rows::Mapped(m),
            // As `vec!` does when an allocation fails.
            Err(e) => panic!("K/V cache: mapping {n} floats failed: {e}"),
        }
    }
}

impl std::ops::Deref for Rows {
    type Target = [f32];
    fn deref(&self) -> &[f32] {
        match self {
            Rows::Empty => &[],
            // Page-aligned, a whole number of floats.
            Rows::Mapped(m) => bytemuck::cast_slice(&m[..]),
        }
    }
}

impl std::ops::DerefMut for Rows {
    fn deref_mut(&mut self) -> &mut [f32] {
        match self {
            Rows::Empty => &mut [],
            Rows::Mapped(m) => bytemuck::cast_slice_mut(&mut m[..]),
        }
    }
}

impl KvCache {
    /// `n_layers` full layers of the same width.
    pub fn new(n_layers: usize, max_seq_len: usize, kv_dim: usize) -> Self {
        let mut layers = Vec::with_capacity(n_layers);
        for _ in 0..n_layers {
            layers.push(LayerCache {
                k: Rows::zeroed(max_seq_len * kv_dim),
                v: Rows::zeroed(max_seq_len * kv_dim),
                kv_dim,
                rows: max_seq_len,
            });
        }
        Self {
            layers,
            max_seq_len,
            kv_dim,
        }
    }

    /// A cache shaped for `cfg`: each layer its own width, sliding layers
    /// a ring of [`ring_capacity`]`(window, max_seq_len, slack)` rows.
    /// `slack` is the most rows the caller writes ahead of reading them
    /// or rolls back (1 for the single-token CPU forwards).
    pub fn for_config(cfg: &LlamaConfig, max_seq_len: usize, slack: usize) -> Self {
        let mut layers = Vec::with_capacity(cfg.n_layers);
        for i in 0..cfg.n_layers {
            let g = cfg.layer(i);
            let rows = match (g.sliding, cfg.arch_flags.sliding_window) {
                (true, Some(w)) => ring_capacity(w, max_seq_len, slack),
                _ => max_seq_len,
            };
            let kv_dim = g.kv_dim();
            layers.push(LayerCache {
                k: Rows::zeroed(rows * kv_dim),
                v: Rows::zeroed(rows * kv_dim),
                kv_dim,
                rows,
            });
        }
        Self {
            layers,
            max_seq_len,
            kv_dim: cfg.max_kv_dim(),
        }
    }

    pub fn append(
        &mut self,
        layer: usize,
        position: usize,
        k: &[f32],
        v: &[f32],
    ) -> Result<(), EngineError> {
        if position >= self.max_seq_len {
            return Err(EngineError::ContextOverflow {
                position,
                capacity: self.max_seq_len,
            });
        }
        let l = &mut self.layers[layer];
        debug_assert_eq!(k.len(), l.kv_dim);
        debug_assert_eq!(v.len(), l.kv_dim);
        let off = cache_row(position, l.rows) * l.kv_dim;
        l.k[off..off + l.kv_dim].copy_from_slice(k);
        l.v[off..off + l.kv_dim].copy_from_slice(v);
        Ok(())
    }

    /// Row width of `layer`.
    pub fn layer_kv_dim(&self, layer: usize) -> usize {
        self.layers[layer].kv_dim
    }

    /// Rows `layer` holds (`max_seq_len`, or its ring's capacity).
    pub fn layer_rows(&self, layer: usize) -> usize {
        self.layers[layer].rows
    }

    /// `layer`'s whole K and V buffers with its row width and row count,
    /// for a loop that addresses many positions (`cache_row(pos, rows) *
    /// kv_dim`).
    pub fn layer_buffers(&self, layer: usize) -> (&[f32], &[f32], usize, usize) {
        let l = &self.layers[layer];
        (&l.k[..], &l.v[..], l.kv_dim, l.rows)
    }

    /// The K row of `pos` in `layer`.
    #[inline]
    pub fn k_row(&self, layer: usize, pos: usize) -> &[f32] {
        let l = &self.layers[layer];
        let off = cache_row(pos, l.rows) * l.kv_dim;
        &l.k[off..off + l.kv_dim]
    }

    /// The V row of `pos` in `layer`.
    #[inline]
    pub fn v_row(&self, layer: usize, pos: usize) -> &[f32] {
        let l = &self.layers[layer];
        let off = cache_row(pos, l.rows) * l.kv_dim;
        &l.v[off..off + l.kv_dim]
    }

    /// Read-only view of a full layer's K cache up to and including
    /// `position`: `[(position + 1) * kv_dim]`. Not meaningful for a ring.
    pub fn k_up_to(&self, layer: usize, position: usize) -> &[f32] {
        let l = &self.layers[layer];
        debug_assert!(position < l.rows, "k_up_to on a wrapped ring");
        &l.k[..(position + 1) * l.kv_dim]
    }

    pub fn v_up_to(&self, layer: usize, position: usize) -> &[f32] {
        let l = &self.layers[layer];
        debug_assert!(position < l.rows, "v_up_to on a wrapped ring");
        &l.v[..(position + 1) * l.kv_dim]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_rows_wrap_and_full_rows_do_not() {
        assert_eq!(ring_capacity(1025, 8192, 512), 1537);
        assert_eq!(ring_capacity(1025, 1200, 512), 1200);
        assert_eq!(cache_row(5, 8192), 5);
        assert_eq!(cache_row(1537 + 3, 1537), 3);
    }
}
