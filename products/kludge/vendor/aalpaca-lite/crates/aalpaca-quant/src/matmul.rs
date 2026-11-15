//! Matrix-vector multiply against quantized weights, without dequantizing
//! the whole matrix up front.
//!
//! Saves ~4× memory vs. eager-F32 dequantization (a 1 GB Q8_0 weight stays
//! 1 GB instead of expanding to 4 GB) and improves cache locality on the
//! streaming weight reads. Per-block dequant happens inside the SIMD kernel
//! in `aalpaca_kernels_portable::matmul`.

// Index loops are deliberate in kernel code so they match the scalar
// references and the block layouts line for line.
#![allow(clippy::needless_range_loop)]

use std::sync::atomic::{AtomicBool, Ordering};

use aalpaca_kernels_portable::gemm::{
    Q8ActPanel, gemm_q4_k_q8, gemm_q6_k_q8, gemm_q8_0_q8, gemm_q8_available,
};
use aalpaca_kernels_portable::matmul::{
    Q8Act, dot_q3_k_x_f32, dot_q3_k_x_f32_batched, dot_q4_k_q8, dot_q4_k_x_f32,
    dot_q4_k_x_f32_batched, dot_q5_k_x_f32, dot_q5_k_x_f32_batched, dot_q6_k_q8, dot_q6_k_x_f32,
    dot_q6_k_x_f32_batched, dot_q8_0_q8, dot_q8_0_q8_available, dot_q8_0_x_f32,
    dot_q8_0_x_f32_batched, quantize_q8_act,
};

/// Whether the Q8_0, Q4_K and Q6_K matmuls quantize their activations to int8
/// and use the `SDOT` kernels (on CPUs that have them). On by default:
/// it is what makes CPU decode bandwidth-bound rather than
/// instruction-bound, at the cost of quantizing activations to 8 bits
/// per 32-wide block, the same trade every mainstream CPU runner makes.
/// Off gives the exact f32-activation kernels, which the GPU agreement
/// tests use as their reference.
static INT8_ACTIVATIONS: AtomicBool = AtomicBool::new(true);

pub fn set_int8_activations(on: bool) {
    INT8_ACTIVATIONS.store(on, Ordering::Relaxed);
}

pub fn int8_activations() -> bool {
    INT8_ACTIVATIONS.load(Ordering::Relaxed)
}

/// The switch is on and this CPU has `SDOT` (one check covers every
/// int8 kernel: they share the activation format and the instruction).
fn use_int8() -> bool {
    int8_activations() && dot_q8_0_q8_available()
}

/// The batched int8 path takes the GEMM tiles when the CPU has an int8
/// tile instruction (`dotprod` or `i8mm`); the single-row dots are the
/// fallback and the `batch == 1` path.
fn use_int8_gemm() -> bool {
    int8_activations() && gemm_q8_available()
}

/// Rows per rayon task for the int8 drivers. Handing the pool one row
/// at a time cost two thirds of the machine on the 3B's shapes (its
/// 14 MB gate matmul ran at 53 GB/s on ten threads against 92 GB/s
/// with 64-row chunks, and the 1.8 MB K projection at 20 against 33):
/// the split-and-steal bookkeeping per row is on the order of the row's
/// dot product. About 128 KB of weights per task keeps the bookkeeping
/// under a percent while leaving enough tasks to balance the
/// efficiency cores and whatever else the machine is running.
fn row_chunk(bytes_per_row: usize) -> usize {
    (128 * 1024 / bytes_per_row.max(1)).clamp(8, 64)
}

/// Generic int8-path drivers shared by the kinds that have an int8 dot:
/// `x` quantized once per matmul (per batch row for the batched form),
/// every weight row dotted against it, parallel over row chunks past
/// the threshold. There is no per-block decode to amortize across a
/// batch (the weights are read raw), so the batched form is the
/// single-row loop per batch element.
fn matmul_q8act_with_dot(
    bytes: &[u8],
    n_out: usize,
    bytes_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    dot: fn(&[u8], &[Q8Act]) -> f32,
) {
    let mut xq = Vec::new();
    quantize_q8_act(x, &mut xq);
    if n_out < MATMUL_PARALLEL_THRESHOLD {
        for i in 0..n_out {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            out[i] = dot(row, &xq);
        }
    } else {
        use rayon::prelude::*;
        let chunk = row_chunk(bytes_per_row);
        out.par_chunks_mut(chunk)
            .zip(bytes.par_chunks(chunk * bytes_per_row))
            .for_each(|(dsts, rows)| {
                for (dst, row) in dsts.iter_mut().zip(rows.chunks_exact(bytes_per_row)) {
                    *dst = dot(row, &xq);
                }
            });
    }
}

/// A kind's int8 kernels: the single-row dot and the GEMM tile.
type Int8Kernels = (
    fn(&[u8], &[Q8Act]) -> f32,
    fn(&[u8], usize, &Q8ActPanel, &mut [f32]),
);

/// The batched int8 driver: activations packed once into a panel, then
/// every chunk of weight rows goes through the register-tiled GEMM
/// (two rows × four activations per tile, so a row's decode is paid
/// once per four activations); or, on a CPU without an int8 tile
/// instruction, the single-row dot per activation.
fn matmul_q8act_batched_with_dot(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
    (dot, gemm): Int8Kernels,
) {
    use rayon::prelude::*;
    // The callers assert `bytes.len() == n_out * bytes_per_row`.
    let bytes_per_row = bytes.len() / n_out;
    if use_int8_gemm() {
        let panel = pack_panel(x, n_in, batch_size);
        gemm_targets(
            &panel,
            vec![GemmTarget {
                gemm,
                bytes,
                n_out,
                out,
            }],
        );
    } else {
        let mut tmp = vec![0.0_f32; n_out * batch_size];
        let chunk = row_chunk(bytes_per_row);
        let mut xq: Vec<Vec<Q8Act>> = vec![Vec::new(); batch_size];
        for (b, xb) in xq.iter_mut().enumerate() {
            quantize_q8_act(&x[b * n_in..(b + 1) * n_in], xb);
        }
        tmp.par_chunks_mut(chunk * batch_size)
            .zip(bytes.par_chunks(chunk * bytes_per_row))
            .for_each(|(outs, rows)| {
                for (row_outs, row) in outs
                    .chunks_exact_mut(batch_size)
                    .zip(rows.chunks_exact(bytes_per_row))
                {
                    for (o, xb) in row_outs.iter_mut().zip(&xq) {
                        *o = dot(row, xb);
                    }
                }
            });
        transpose_rows_to_batch(&tmp, out, n_out, batch_size);
    }
}

/// `out[b][i] = tmp[i][b]`: a driver's `[n_out][batch]` result into the
/// caller's `[batch][n_out]`, parallel over batch rows. Each task writes
/// one output row front to back and reads `tmp` down a column with a
/// stride of `batch * 4` bytes (128 B at a 32-row chunk), which stays in
/// cache; the other order wrote with a stride of `n_out * 4` bytes, a
/// multiple of 4 KB on every real shape, so every write of a column
/// landed in the same L1 set.
fn transpose_rows_to_batch(tmp: &[f32], out: &mut [f32], n_out: usize, batch: usize) {
    use rayon::prelude::*;
    debug_assert_eq!(tmp.len(), n_out * batch);
    debug_assert_eq!(out.len(), n_out * batch);
    let row = |b: usize, dst: &mut [f32]| {
        for (i, o) in dst.iter_mut().enumerate() {
            *o = tmp[i * batch + b];
        }
    };
    if n_out * batch < 1 << 16 {
        for (b, dst) in out.chunks_exact_mut(n_out).enumerate() {
            row(b, dst);
        }
    } else {
        out.par_chunks_exact_mut(n_out)
            .enumerate()
            .for_each(|(b, dst)| row(b, dst));
    }
}

/// The activations of a batched int8 matmul, quantized into the GEMM
/// panel: in parallel over ranges of 32-wide blocks once the panel is
/// large enough to pay for the fan-out, each task quantizing its
/// blocks of every activation into its own part of the panel. The
/// bytes are those of [`Q8ActPanel::pack`].
pub fn pack_panel(x: &[f32], n_in: usize, n_act: usize) -> Q8ActPanel {
    use rayon::prelude::*;
    let mut panel = Q8ActPanel::zeroed(n_in, n_act);
    let (n_slots, blocks) = (panel.n_slots, panel.blocks);
    // About 16K activation elements per task.
    let per_task = (16 * 1024 / (32 * n_act.max(1))).clamp(1, blocks.max(1));
    let Q8ActPanel {
        d, sum, q, q_pairs, ..
    } = &mut panel;
    if blocks <= per_task {
        Q8ActPanel::pack_blocks(x, n_in, n_act, 0, d, sum, q, q_pairs);
    } else {
        d.par_chunks_mut(per_task * n_slots)
            .zip(sum.par_chunks_mut(per_task * n_slots))
            .zip(q.par_chunks_mut(per_task * n_slots * 32))
            .zip(q_pairs.par_chunks_mut(per_task * n_slots * 32))
            .enumerate()
            .for_each(|(t, (((d, sum), q), q_pairs))| {
                Q8ActPanel::pack_blocks(x, n_in, n_act, t * per_task, d, sum, q, q_pairs);
            });
    }
    panel
}

/// One weight of a batched int8 matmul over a shared panel: its GEMM
/// tile, its rows, and its `[batch][n_out]` output.
struct GemmTarget<'a> {
    gemm: fn(&[u8], usize, &Q8ActPanel, &mut [f32]),
    bytes: &'a [u8],
    n_out: usize,
    out: &'a mut [f32],
}

thread_local! {
    /// A GEMM task's `[rows][batch]` result before it is scattered into
    /// the output rows. Grown on demand and kept, so a pool thread
    /// allocates it once.
    static GEMM_TILE_OUT: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Every target's row chunks through its GEMM tile under one rayon
/// fan-out. A task owns one chunk of one target's rows and, for every
/// activation, that chunk's stripe of the output row, so the tile's
/// `[rows][batch]` result goes from a small per-thread buffer straight
/// into the caller's `[batch][n_out]` layout: no `n_out × batch`
/// temporary and no separate transpose pass. Chunks are the same as
/// one call per target would cut, and the tile works row by row, so the
/// values are those of the per-target calls bit for bit.
fn gemm_targets(panel: &Q8ActPanel, targets: Vec<GemmTarget<'_>>) {
    use rayon::prelude::*;
    let batch = panel.n_act;
    let mut tasks: Vec<GemmTask<'_>> = Vec::new();
    for t in targets {
        let bytes_per_row = t.bytes.len() / t.n_out;
        let chunk = row_chunk(bytes_per_row);
        let first = tasks.len();
        for rows in t.bytes.chunks(chunk * bytes_per_row) {
            tasks.push((t.gemm, rows, bytes_per_row, Vec::with_capacity(batch)));
        }
        for out_row in t.out.chunks_exact_mut(t.n_out) {
            for (c, stripe) in out_row.chunks_mut(chunk).enumerate() {
                tasks[first + c].3.push(stripe);
            }
        }
    }
    let run = |(gemm, rows, bytes_per_row, mut stripes): GemmTask<'_>| {
        let n_rows = rows.len() / bytes_per_row;
        GEMM_TILE_OUT.with_borrow_mut(|tile| {
            if tile.len() < n_rows * batch {
                tile.resize(n_rows * batch, 0.0);
            }
            let tile = &mut tile[..n_rows * batch];
            gemm(rows, n_rows, panel, tile);
            for (b, stripe) in stripes.iter_mut().enumerate() {
                for (r, o) in stripe.iter_mut().enumerate() {
                    *o = tile[r * batch + b];
                }
            }
        });
    };
    if tasks.len() == 1 {
        tasks.into_iter().for_each(run);
    } else {
        tasks.into_par_iter().for_each(run);
    }
}

/// A kind's GEMM tile.
type GemmFn = fn(&[u8], usize, &Q8ActPanel, &mut [f32]);

/// One task of [`gemm_targets`]: the tile, a chunk of rows, the bytes
/// per row, and the chunk's stripe of every output row.
type GemmTask<'a> = (GemmFn, &'a [u8], usize, Vec<&'a mut [f32]>);

/// A kind's single-row int8 dot.
type DotFn = fn(&[u8], &[Q8Act]) -> f32;

/// One task of [`matmul_q8act_many`]: the dot, a chunk of outputs, its
/// rows, and the bytes per row.
type DotTask<'a> = (DotFn, &'a mut [f32], &'a [u8], usize);

/// The quantized kinds with int8 kernels, for the fused drivers.
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Int8Kind {
    Q8_0,
    Q4_K,
    Q6_K,
}

impl Int8Kind {
    fn kernels(self) -> Int8Kernels {
        match self {
            Int8Kind::Q8_0 => (dot_q8_0_q8, gemm_q8_0_q8),
            Int8Kind::Q4_K => (dot_q4_k_q8, gemm_q4_k_q8),
            Int8Kind::Q6_K => (dot_q6_k_q8, gemm_q6_k_q8),
        }
    }

    fn bytes_per_row(self, n_in: usize) -> usize {
        match self {
            Int8Kind::Q8_0 => {
                assert_eq!(n_in % Q8_0_BLOCK, 0, "n_in {n_in} not a multiple of 32");
                n_in / Q8_0_BLOCK * Q8_0_BYTES_PER_BLOCK
            }
            Int8Kind::Q4_K => {
                assert_eq!(n_in % Q4_K_BLOCK, 0, "n_in {n_in} not a multiple of 256");
                n_in / Q4_K_BLOCK * Q4_K_BYTES_PER_BLOCK
            }
            Int8Kind::Q6_K => {
                assert_eq!(n_in % Q6_K_BLOCK, 0, "n_in {n_in} not a multiple of 256");
                n_in / Q6_K_BLOCK * Q6_K_BYTES_PER_BLOCK
            }
        }
    }

    /// The per-weight entry point, for the paths that do not fuse.
    fn matmul(self, bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
        match self {
            Int8Kind::Q8_0 => matmul_q8_0_f32(bytes, n_out, n_in, x, out),
            Int8Kind::Q4_K => matmul_q4_k_f32(bytes, n_out, n_in, x, out),
            Int8Kind::Q6_K => matmul_q6_k_f32(bytes, n_out, n_in, x, out),
        }
    }

    /// The per-weight batched entry point.
    fn matmul_batched(
        self,
        bytes: &[u8],
        n_out: usize,
        n_in: usize,
        x: &[f32],
        out: &mut [f32],
        batch: usize,
    ) {
        match self {
            Int8Kind::Q8_0 => matmul_q8_0_f32_batched(bytes, n_out, n_in, x, out, batch),
            Int8Kind::Q4_K => matmul_q4_k_f32_batched(bytes, n_out, n_in, x, out, batch),
            Int8Kind::Q6_K => matmul_q6_k_f32_batched(bytes, n_out, n_in, x, out, batch),
        }
    }
}

/// One weight of a fused matmul: its kind, its `[n_out][n_in]` bytes,
/// and its output (`n_out`, or `batch × n_out` for the batched form).
pub struct Q8Target<'a> {
    pub kind: Int8Kind,
    pub bytes: &'a [u8],
    pub n_out: usize,
    pub out: &'a mut [f32],
}

/// `target.out = target @ x` for every target, the same values as one
/// `matmul_q*_f32` call per target, with `x` quantized once and every
/// target's row chunks under one rayon fan-out (the Q/K/V projections,
/// or gate and up, of one layer). With int8 activations off, the
/// per-target calls.
pub fn matmul_q8act_many(x: &[f32], n_in: usize, targets: &mut [Q8Target<'_>]) {
    use rayon::prelude::*;
    assert_eq!(x.len(), n_in);
    for t in targets.iter() {
        assert_eq!(t.bytes.len(), t.n_out * t.kind.bytes_per_row(n_in));
        assert_eq!(t.out.len(), t.n_out);
    }
    if !use_int8() {
        for t in targets.iter_mut() {
            t.kind.matmul(t.bytes, t.n_out, n_in, x, t.out);
        }
        return;
    }
    let mut xq = Vec::new();
    quantize_q8_act(x, &mut xq);
    let mut tasks: Vec<DotTask<'_>> = Vec::new();
    for t in targets.iter_mut() {
        let bytes_per_row = t.kind.bytes_per_row(n_in);
        let chunk = row_chunk(bytes_per_row);
        let dot = t.kind.kernels().0;
        for (dsts, rows) in t
            .out
            .chunks_mut(chunk)
            .zip(t.bytes.chunks(chunk * bytes_per_row))
        {
            tasks.push((dot, dsts, rows, bytes_per_row));
        }
    }
    tasks
        .into_par_iter()
        .for_each(|(dot, dsts, rows, bytes_per_row)| {
            for (dst, row) in dsts.iter_mut().zip(rows.chunks_exact(bytes_per_row)) {
                *dst = dot(row, &xq);
            }
        });
}

/// The batched form of [`matmul_q8act_many`]: `x` is `[batch][n_in]`,
/// each target's `out` `[batch][n_out]`; one panel for every target and
/// one fan-out over all of their row chunks through the GEMM tiles. The
/// same values as one `matmul_q*_f32_batched` call per target (which a
/// CPU without an int8 tile, or int8 activations off, gets).
pub fn matmul_q8act_many_batched(
    x: &[f32],
    n_in: usize,
    batch: usize,
    targets: &mut [Q8Target<'_>],
) {
    assert_eq!(x.len(), batch * n_in);
    for t in targets.iter() {
        assert_eq!(t.bytes.len(), t.n_out * t.kind.bytes_per_row(n_in));
        assert_eq!(t.out.len(), batch * t.n_out);
    }
    if batch == 0 {
        return;
    }
    if batch == 1 {
        return matmul_q8act_many(x, n_in, targets);
    }
    if !(use_int8() && use_int8_gemm()) {
        for t in targets.iter_mut() {
            t.kind
                .matmul_batched(t.bytes, t.n_out, n_in, x, t.out, batch);
        }
        return;
    }
    let panel = pack_panel(x, n_in, batch);
    gemm_targets(
        &panel,
        targets
            .iter_mut()
            .map(|t| GemmTarget {
                gemm: t.kind.kernels().1,
                bytes: t.bytes,
                n_out: t.n_out,
                out: &mut *t.out,
            })
            .collect(),
    );
}

/// Bytes per Q8_0 block (32 elements).
const Q8_0_BYTES_PER_BLOCK: usize = 34;
const Q8_0_BLOCK: usize = 32;

/// Bytes per Q3_K block (256 elements).
const Q3_K_BYTES_PER_BLOCK: usize = 110;
const Q3_K_BLOCK: usize = 256;

/// Bytes per Q4_K block (256 elements).
const Q4_K_BYTES_PER_BLOCK: usize = 144;
const Q4_K_BLOCK: usize = 256;

/// Bytes per Q5_K block (256 elements).
const Q5_K_BYTES_PER_BLOCK: usize = 176;
const Q5_K_BLOCK: usize = 256;

/// Bytes per Q6_K block (256 elements).
const Q6_K_BYTES_PER_BLOCK: usize = 210;
const Q6_K_BLOCK: usize = 256;

// (The `batched_quant_matmul!` macro that produced the rayon-over-batch
// path was inlined into per-kind functions during slices 6 + 6b once
// every kind got its own dequant-once dot kernel. The shared driver is
// `matmul_batched_with_dot`, defined below.)

/// Slice 6: Q4_K + Q8_0 use the per-block-decode-once batched dot
/// kernels (`dot_q*_x_f32_batched`). Per output row, all batch
/// elements share each block's decode work. Parallelizes over output
/// rows; writes into a temp `[n_out, batch]` then transposes to the
/// caller-visible `[batch, n_out]` layout. The transpose is O(n_out × batch),
/// trivial next to the matmul.
pub fn matmul_q4_k_f32_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    assert_eq!(n_in % Q4_K_BLOCK, 0, "n_in {n_in} not a multiple of 256");
    let blocks_per_row = n_in / Q4_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q4_K_BYTES_PER_BLOCK;
    assert_eq!(bytes.len(), n_out * bytes_per_row);
    assert_eq!(x.len(), batch_size * n_in);
    assert_eq!(out.len(), batch_size * n_out);
    if batch_size == 0 {
        return;
    }
    if batch_size == 1 {
        return matmul_q4_k_f32(bytes, n_out, n_in, x, out);
    }
    if use_int8() {
        matmul_q4_k_q8act_batched(bytes, n_out, n_in, x, out, batch_size);
    } else {
        matmul_q4_k_exact_batched(bytes, n_out, n_in, x, out, batch_size);
    }
}

/// The exact f32-activation batched path (dequant-once batched dot).
fn matmul_q4_k_exact_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    let blocks_per_row = n_in / Q4_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q4_K_BYTES_PER_BLOCK;
    matmul_batched_with_dot(
        bytes,
        n_out,
        bytes_per_row,
        blocks_per_row,
        x,
        out,
        batch_size,
        dot_q4_k_x_f32_batched,
    );
}

/// The int8-activation batched path.
fn matmul_q4_k_q8act_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    matmul_q8act_batched_with_dot(
        bytes,
        n_out,
        n_in,
        x,
        out,
        batch_size,
        (dot_q4_k_q8, gemm_q4_k_q8),
    );
}

pub fn matmul_q8_0_f32_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    assert_eq!(n_in % Q8_0_BLOCK, 0, "n_in {n_in} not a multiple of 32");
    let blocks_per_row = n_in / Q8_0_BLOCK;
    let bytes_per_row = blocks_per_row * Q8_0_BYTES_PER_BLOCK;
    assert_eq!(bytes.len(), n_out * bytes_per_row);
    assert_eq!(x.len(), batch_size * n_in);
    assert_eq!(out.len(), batch_size * n_out);
    if batch_size == 0 {
        return;
    }
    if batch_size == 1 {
        return matmul_q8_0_f32(bytes, n_out, n_in, x, out);
    }
    if use_int8() {
        matmul_q8_0_q8act_batched(bytes, n_out, n_in, x, out, batch_size);
    } else {
        matmul_q8_0_exact_batched(bytes, n_out, n_in, x, out, batch_size);
    }
}

/// The exact f32-activation batched path (dequant-once batched dot).
/// Callers go through `matmul_q8_0_f32_batched`, which picks the path;
/// tests call this directly to pin the reference.
fn matmul_q8_0_exact_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    let blocks_per_row = n_in / Q8_0_BLOCK;
    let bytes_per_row = blocks_per_row * Q8_0_BYTES_PER_BLOCK;
    matmul_batched_with_dot(
        bytes,
        n_out,
        bytes_per_row,
        blocks_per_row,
        x,
        out,
        batch_size,
        dot_q8_0_x_f32_batched,
    );
}

/// The int8-activation batched path.
fn matmul_q8_0_q8act_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    matmul_q8act_batched_with_dot(
        bytes,
        n_out,
        n_in,
        x,
        out,
        batch_size,
        (dot_q8_0_q8, gemm_q8_0_q8),
    );
}

/// Generic driver: per output row, call the supplied batched-dot
/// kernel to compute one slot per batch element; write into a temp
/// `[n_out, batch]` (rayon-parallel over rows); finally transpose to
/// the caller-visible `[batch, n_out]`.
#[allow(clippy::too_many_arguments)]
fn matmul_batched_with_dot<F>(
    bytes: &[u8],
    n_out: usize,
    bytes_per_row: usize,
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
    dot: F,
) where
    F: Fn(&[u8], usize, &[f32], &mut [f32], usize) + Sync,
{
    use rayon::prelude::*;
    let mut tmp = vec![0.0_f32; n_out * batch_size];
    tmp.par_chunks_exact_mut(batch_size)
        .enumerate()
        .for_each(|(i, row_outs)| {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            dot(row, blocks_per_row, x, row_outs, batch_size);
        });
    transpose_rows_to_batch(&tmp, out, n_out, batch_size);
}

pub fn matmul_q3_k_f32_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    assert_eq!(n_in % Q3_K_BLOCK, 0, "n_in {n_in} not a multiple of 256");
    let blocks_per_row = n_in / Q3_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q3_K_BYTES_PER_BLOCK;
    assert_eq!(bytes.len(), n_out * bytes_per_row);
    assert_eq!(x.len(), batch_size * n_in);
    assert_eq!(out.len(), batch_size * n_out);
    if batch_size == 0 {
        return;
    }
    if batch_size == 1 {
        return matmul_q3_k_f32(bytes, n_out, n_in, x, out);
    }
    matmul_batched_with_dot(
        bytes,
        n_out,
        bytes_per_row,
        blocks_per_row,
        x,
        out,
        batch_size,
        dot_q3_k_x_f32_batched,
    );
}

pub fn matmul_q5_k_f32_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    assert_eq!(n_in % Q5_K_BLOCK, 0, "n_in {n_in} not a multiple of 256");
    let blocks_per_row = n_in / Q5_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q5_K_BYTES_PER_BLOCK;
    assert_eq!(bytes.len(), n_out * bytes_per_row);
    assert_eq!(x.len(), batch_size * n_in);
    assert_eq!(out.len(), batch_size * n_out);
    if batch_size == 0 {
        return;
    }
    if batch_size == 1 {
        return matmul_q5_k_f32(bytes, n_out, n_in, x, out);
    }
    matmul_batched_with_dot(
        bytes,
        n_out,
        bytes_per_row,
        blocks_per_row,
        x,
        out,
        batch_size,
        dot_q5_k_x_f32_batched,
    );
}

pub fn matmul_q6_k_f32_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    assert_eq!(n_in % Q6_K_BLOCK, 0, "n_in {n_in} not a multiple of 256");
    let blocks_per_row = n_in / Q6_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q6_K_BYTES_PER_BLOCK;
    assert_eq!(bytes.len(), n_out * bytes_per_row);
    assert_eq!(x.len(), batch_size * n_in);
    assert_eq!(out.len(), batch_size * n_out);
    if batch_size == 0 {
        return;
    }
    if batch_size == 1 {
        return matmul_q6_k_f32(bytes, n_out, n_in, x, out);
    }
    if use_int8() {
        matmul_q6_k_q8act_batched(bytes, n_out, n_in, x, out, batch_size);
    } else {
        matmul_q6_k_exact_batched(bytes, n_out, n_in, x, out, batch_size);
    }
}

/// The exact f32-activation batched path (dequant-once batched dot).
fn matmul_q6_k_exact_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    let blocks_per_row = n_in / Q6_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q6_K_BYTES_PER_BLOCK;
    matmul_batched_with_dot(
        bytes,
        n_out,
        bytes_per_row,
        blocks_per_row,
        x,
        out,
        batch_size,
        dot_q6_k_x_f32_batched,
    );
}

/// The int8-activation batched path.
fn matmul_q6_k_q8act_batched(
    bytes: &[u8],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    matmul_q8act_batched_with_dot(
        bytes,
        n_out,
        n_in,
        x,
        out,
        batch_size,
        (dot_q6_k_q8, gemm_q6_k_q8),
    );
}

/// `out = weight @ x`, where `weight` is `[n_out, n_in]` Q8_0 (raw GGUF bytes).
///
/// `n_in` must be a multiple of 32 (the Q8_0 block size). For Llama-family
/// shapes (n_embd 2048 / 8192, ffn 8192) this is always satisfied.
///
/// Parallelizes across output rows above `MATMUL_PARALLEL_THRESHOLD`.
pub fn matmul_q8_0_f32(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    assert_eq!(n_in % Q8_0_BLOCK, 0, "n_in {n_in} not a multiple of 32");
    let blocks_per_row = n_in / Q8_0_BLOCK;
    let bytes_per_row = blocks_per_row * Q8_0_BYTES_PER_BLOCK;
    assert_eq!(
        bytes.len(),
        n_out * bytes_per_row,
        "expected {} bytes, got {}",
        n_out * bytes_per_row,
        bytes.len()
    );
    assert_eq!(x.len(), n_in);
    assert_eq!(out.len(), n_out);

    if use_int8() {
        matmul_q8_0_q8act(bytes, n_out, n_in, x, out);
    } else {
        matmul_q8_0_exact(bytes, n_out, n_in, x, out);
    }
}

/// The exact f32-activation path. Callers go through `matmul_q8_0_f32`,
/// which picks the path; tests call this directly to pin the reference.
fn matmul_q8_0_exact(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    let blocks_per_row = n_in / Q8_0_BLOCK;
    let bytes_per_row = blocks_per_row * Q8_0_BYTES_PER_BLOCK;
    if n_out < MATMUL_PARALLEL_THRESHOLD {
        for i in 0..n_out {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            out[i] = dot_q8_0_x_f32(row, blocks_per_row, x);
        }
    } else {
        use rayon::prelude::*;
        out.par_iter_mut().enumerate().for_each(|(i, dst)| {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            *dst = dot_q8_0_x_f32(row, blocks_per_row, x);
        });
    }
}

/// The int8-activation path: `x` is quantized once to `Q8Act` blocks and
/// every weight row takes the `SDOT` dot against it.
fn matmul_q8_0_q8act(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    let bytes_per_row = (n_in / Q8_0_BLOCK) * Q8_0_BYTES_PER_BLOCK;
    matmul_q8act_with_dot(bytes, n_out, bytes_per_row, x, out, dot_q8_0_q8);
}

/// `out = weight @ x`, where `weight` is `[n_out, n_in]` Q3_K (raw GGUF bytes).
///
/// `n_in` must be a multiple of 256 (the Q3_K block size).
pub fn matmul_q3_k_f32(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    assert_eq!(n_in % Q3_K_BLOCK, 0, "n_in {n_in} not a multiple of 256");
    let blocks_per_row = n_in / Q3_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q3_K_BYTES_PER_BLOCK;
    assert_eq!(
        bytes.len(),
        n_out * bytes_per_row,
        "expected {} bytes, got {}",
        n_out * bytes_per_row,
        bytes.len()
    );
    assert_eq!(x.len(), n_in);
    assert_eq!(out.len(), n_out);

    if n_out < MATMUL_PARALLEL_THRESHOLD {
        for i in 0..n_out {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            out[i] = dot_q3_k_x_f32(row, blocks_per_row, x);
        }
    } else {
        use rayon::prelude::*;
        out.par_iter_mut().enumerate().for_each(|(i, dst)| {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            *dst = dot_q3_k_x_f32(row, blocks_per_row, x);
        });
    }
}

/// `out = weight @ x`, where `weight` is `[n_out, n_in]` Q4_K (raw GGUF bytes).
///
/// `n_in` must be a multiple of 256 (the Q4_K block size).
pub fn matmul_q4_k_f32(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    assert_eq!(n_in % Q4_K_BLOCK, 0, "n_in {n_in} not a multiple of 256");
    let blocks_per_row = n_in / Q4_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q4_K_BYTES_PER_BLOCK;
    assert_eq!(
        bytes.len(),
        n_out * bytes_per_row,
        "expected {} bytes, got {}",
        n_out * bytes_per_row,
        bytes.len()
    );
    assert_eq!(x.len(), n_in);
    assert_eq!(out.len(), n_out);

    if use_int8() {
        matmul_q4_k_q8act(bytes, n_out, n_in, x, out);
    } else {
        matmul_q4_k_exact(bytes, n_out, n_in, x, out);
    }
}

/// The exact f32-activation path. Tests call this directly to pin the
/// reference (the process-wide switch races across parallel tests).
fn matmul_q4_k_exact(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    let blocks_per_row = n_in / Q4_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q4_K_BYTES_PER_BLOCK;
    if n_out < MATMUL_PARALLEL_THRESHOLD {
        for i in 0..n_out {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            out[i] = dot_q4_k_x_f32(row, blocks_per_row, x);
        }
    } else {
        use rayon::prelude::*;
        out.par_iter_mut().enumerate().for_each(|(i, dst)| {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            *dst = dot_q4_k_x_f32(row, blocks_per_row, x);
        });
    }
}

/// The int8-activation path.
fn matmul_q4_k_q8act(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    let bytes_per_row = (n_in / Q4_K_BLOCK) * Q4_K_BYTES_PER_BLOCK;
    matmul_q8act_with_dot(bytes, n_out, bytes_per_row, x, out, dot_q4_k_q8);
}

/// `out = weight @ x`, where `weight` is `[n_out, n_in]` Q5_K (raw GGUF bytes).
///
/// `n_in` must be a multiple of 256 (the Q5_K block size).
pub fn matmul_q5_k_f32(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    assert_eq!(n_in % Q5_K_BLOCK, 0, "n_in {n_in} not a multiple of 256");
    let blocks_per_row = n_in / Q5_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q5_K_BYTES_PER_BLOCK;
    assert_eq!(
        bytes.len(),
        n_out * bytes_per_row,
        "expected {} bytes, got {}",
        n_out * bytes_per_row,
        bytes.len()
    );
    assert_eq!(x.len(), n_in);
    assert_eq!(out.len(), n_out);

    if n_out < MATMUL_PARALLEL_THRESHOLD {
        for i in 0..n_out {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            out[i] = dot_q5_k_x_f32(row, blocks_per_row, x);
        }
    } else {
        use rayon::prelude::*;
        out.par_iter_mut().enumerate().for_each(|(i, dst)| {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            *dst = dot_q5_k_x_f32(row, blocks_per_row, x);
        });
    }
}

/// `out = weight @ x`, where `weight` is `[n_out, n_in]` Q6_K (raw GGUF bytes).
///
/// `n_in` must be a multiple of 256 (the Q6_K block size).
pub fn matmul_q6_k_f32(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    assert_eq!(n_in % Q6_K_BLOCK, 0, "n_in {n_in} not a multiple of 256");
    let blocks_per_row = n_in / Q6_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q6_K_BYTES_PER_BLOCK;
    assert_eq!(
        bytes.len(),
        n_out * bytes_per_row,
        "expected {} bytes, got {}",
        n_out * bytes_per_row,
        bytes.len()
    );
    assert_eq!(x.len(), n_in);
    assert_eq!(out.len(), n_out);

    if use_int8() {
        matmul_q6_k_q8act(bytes, n_out, n_in, x, out);
    } else {
        matmul_q6_k_exact(bytes, n_out, n_in, x, out);
    }
}

/// The exact f32-activation path. Tests call this directly to pin the
/// reference (the process-wide switch races across parallel tests).
fn matmul_q6_k_exact(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    let blocks_per_row = n_in / Q6_K_BLOCK;
    let bytes_per_row = blocks_per_row * Q6_K_BYTES_PER_BLOCK;
    if n_out < MATMUL_PARALLEL_THRESHOLD {
        for i in 0..n_out {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            out[i] = dot_q6_k_x_f32(row, blocks_per_row, x);
        }
    } else {
        use rayon::prelude::*;
        out.par_iter_mut().enumerate().for_each(|(i, dst)| {
            let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
            *dst = dot_q6_k_x_f32(row, blocks_per_row, x);
        });
    }
}

/// The int8-activation path.
fn matmul_q6_k_q8act(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    let bytes_per_row = (n_in / Q6_K_BLOCK) * Q6_K_BYTES_PER_BLOCK;
    matmul_q8act_with_dot(bytes, n_out, bytes_per_row, x, out, dot_q6_k_q8);
}

/// Same threshold convention as `aalpaca-tensor`. Re-evaluate together.
pub const MATMUL_PARALLEL_THRESHOLD: usize = 256;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passthrough;
    use crate::q8_0;

    /// Naive eager-dequant + scalar matmul, used as the numerical reference.
    fn reference_matmul(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32]) -> Vec<f32> {
        let mut deq = vec![0f32; n_out * n_in];
        q8_0::dequantize(bytes, &mut deq);
        let mut out = vec![0f32; n_out];
        for i in 0..n_out {
            let row = &deq[i * n_in..(i + 1) * n_in];
            out[i] = row.iter().zip(x).map(|(&w, &v)| w * v).sum();
        }
        out
    }

    fn build_q8_0_row_bytes(rows: usize, blocks: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(rows * blocks * 34);
        for r in 0..rows {
            for b in 0..blocks {
                let d = 0.005 * ((b as f32 + 1.0) + r as f32);
                out.extend(&half::f16::from_f32(d).to_bits().to_le_bytes());
                for i in 0..32 {
                    let v = ((r * 1009 + b * 31 + i) as i32 * 7 + 11) % 251 - 125;
                    out.push(v as i8 as u8);
                }
            }
        }
        out
    }

    #[test]
    fn matmul_q8_0_matches_reference() {
        let n_out = 4;
        let n_in = 64; // 2 blocks per row
        let bytes = build_q8_0_row_bytes(n_out, n_in / 32);
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32) * 0.01 - 0.5).collect();
        let mut got = vec![0f32; n_out];
        matmul_q8_0_exact(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul(&bytes, n_out, n_in, &x);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            let rel = (g - e).abs() / denom;
            assert!(rel < 1e-4, "row {i}: got {g} vs expect {e}");
        }
    }

    /// The int8-activation path is off from the exact product by the
    /// activation rounding only: each x is within d/2 of its byte, so
    /// the error is bounded by `Σ |w| · d/2` over the row. The int8
    /// path is called directly, so the test does not depend on the
    /// process-wide switch (which other tests must not touch either:
    /// the unit tests run in parallel in one process).
    #[test]
    fn matmul_q8_0_int8_path_is_within_activation_rounding() {
        let n_out = 8;
        let n_in = 256;
        let bytes = build_q8_0_row_bytes(n_out, n_in / 32);
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32 * 0.37).sin() * 0.8).collect();
        let mut got = vec![0f32; n_out];
        matmul_q8_0_q8act(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul(&bytes, n_out, n_in, &x);
        let bytes_per_row = (n_in / 32) * 34;
        for i in 0..n_out {
            let mut w = vec![0f32; n_in];
            q8_0::dequantize(&bytes[i * bytes_per_row..(i + 1) * bytes_per_row], &mut w);
            let mut bound = 0f32;
            for (blk, xs) in x.chunks_exact(32).enumerate() {
                let amax = xs.iter().fold(0f32, |m, &v| m.max(v.abs()));
                let half_step = amax / 127.0 / 2.0;
                bound += w[blk * 32..(blk + 1) * 32]
                    .iter()
                    .map(|v| v.abs())
                    .sum::<f32>()
                    * half_step;
            }
            assert!(
                (got[i] - expect[i]).abs() <= bound + 1e-5,
                "row {i}: {} vs {} exceeds bound {bound}",
                got[i],
                expect[i]
            );
        }
    }

    /// Where a decode token's time goes on the CPU path, at the Llama
    /// 3.2 3B's shapes (n_embd 3072, ffn 8192, kv 1024, vocab 128256):
    /// per shape, the parallel int8 matmul's time and bandwidth, the
    /// single-thread kernel rate on the same rows, and the pool's
    /// fork-join floor. Sum the per-layer lines × 28 plus the LM head
    /// and compare with the measured ms/token.
    ///
    ///   cargo test -p aalpaca-quant --release --lib -- --ignored --nocapture decode_matmul_profile
    #[test]
    #[ignore]
    fn decode_matmul_profile_3b() {
        use std::time::Instant;
        fn q4_k_rows(n_out: usize, n_in: usize) -> Vec<u8> {
            let bytes_per_row = n_in / 256 * 144;
            (0..n_out * bytes_per_row)
                .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
                .collect()
        }
        fn q6_k_rows(n_out: usize, n_in: usize) -> Vec<u8> {
            let bytes_per_row = n_in / 256 * 210;
            let mut v: Vec<u8> = (0..n_out * bytes_per_row)
                .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
                .collect();
            // Keep the f16 scales finite and small.
            for r in 0..n_out {
                let base = r * bytes_per_row;
                for b in 0..n_in / 256 {
                    let off = base + b * 210 + 208;
                    v[off] = 0x00;
                    v[off + 1] = 0x2c; // ~0.0156
                }
            }
            v
        }
        let threads = rayon::current_num_threads();
        eprintln!("rayon threads: {threads}");

        // Best of several passes: the machine is never quiet, and the
        // minimum is the number least disturbed by other work.
        let passes = 5;
        let best = |f: &mut dyn FnMut(), reps: usize| {
            let mut best = f64::MAX;
            for _ in 0..passes {
                let t0 = Instant::now();
                for _ in 0..reps {
                    f();
                }
                best = best.min(t0.elapsed().as_secs_f64() / reps as f64 * 1e6);
            }
            best
        };

        // Fork-join floor: an empty parallel loop over 256 items.
        let per = best(
            &mut || {
                use rayon::prelude::*;
                let mut v = vec![0u8; 256];
                v.par_iter_mut().for_each(|x| *x = 1);
            },
            2000,
        );
        eprintln!("fork-join floor (256 trivial items): {per:.1} µs");

        let shapes: [(&str, usize, usize, bool, usize); 7] = [
            ("attn_q / attn_output (Q4_K)", 3072, 3072, false, 2),
            ("attn_k (Q4_K)", 1024, 3072, false, 1),
            ("attn_v (Q6_K)", 1024, 3072, true, 1),
            ("ffn_gate / ffn_up (Q4_K)", 8192, 3072, false, 2),
            ("ffn_down (Q4_K)", 3072, 8192, false, 1),
            ("ffn_down (Q6_K layers)", 3072, 8192, true, 0),
            ("LM head (Q6_K)", 128256, 3072, true, 0),
        ];
        let mut per_layer_us = 0.0f64;
        let mut lm_head_us = 0.0f64;
        for (name, n_out, n_in, q6, per_layer) in shapes {
            let bytes = if q6 {
                q6_k_rows(n_out, n_in)
            } else {
                q4_k_rows(n_out, n_in)
            };
            let x: Vec<f32> = (0..n_in).map(|i| ((i as f32) * 0.01).sin()).collect();
            let mut out = vec![0f32; n_out];
            let mb = bytes.len() as f64 / 1e6;
            let reps = (1_000.0 / mb).clamp(3.0, 200.0) as usize;
            // Parallel, through the public entry point (int8 on).
            let par_us = best(
                &mut || {
                    if q6 {
                        matmul_q6_k_f32(&bytes, n_out, n_in, &x, &mut out);
                    } else {
                        matmul_q4_k_f32(&bytes, n_out, n_in, &x, &mut out);
                    }
                },
                reps,
            );
            // Single thread: the kernel over every row, no pool.
            let mut xq = Vec::new();
            quantize_q8_act(&x, &mut xq);
            let bytes_per_row = bytes.len() / n_out;
            let one_us = best(
                &mut || {
                    for i in 0..n_out {
                        let row = &bytes[i * bytes_per_row..(i + 1) * bytes_per_row];
                        out[i] = if q6 {
                            dot_q6_k_q8(row, &xq)
                        } else {
                            dot_q4_k_q8(row, &xq)
                        };
                    }
                },
                (reps / 4).max(1),
            );
            eprintln!(
                "{name:32} {mb:7.1} MB  parallel {par_us:8.0} µs ({:6.1} GB/s)  1 thread {one_us:8.0} µs ({:5.1} GB/s)  speedup {:.1}x",
                mb / par_us * 1e3,
                mb / one_us * 1e3,
                one_us / par_us
            );
            if per_layer > 0 {
                per_layer_us += par_us * per_layer as f64;
            } else if n_out == 128256 {
                lm_head_us = par_us;
            }
        }
        eprintln!(
            "per layer (Q4_K rows) {:.0} µs × 28 = {:.1} ms; LM head {:.1} ms; matmul total ≈ {:.1} ms/token",
            per_layer_us,
            per_layer_us * 28.0 / 1e3,
            lm_head_us / 1e3,
            (per_layer_us * 28.0 + lm_head_us) / 1e3
        );
    }

    /// Fan-out alternatives at the 3B's ffn_gate shape (8192 × 3072
    /// Q4_K, 14 MB) and attn_k (1024 × 3072, 1.8 MB): rayon as used,
    /// rayon with static chunks, and a persistent spinning pool that
    /// hands out row chunks from an atomic counter.
    ///
    ///   cargo test -p aalpaca-quant --release --lib -- --ignored --nocapture fanout_alternatives
    #[test]
    #[ignore]
    fn fanout_alternatives_3b() {
        use rayon::prelude::*;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Instant;

        fn q4_k_rows(n_out: usize, n_in: usize) -> Vec<u8> {
            let bytes_per_row = n_in / 256 * 144;
            (0..n_out * bytes_per_row)
                .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
                .collect()
        }
        let threads = rayon::current_num_threads();
        eprintln!("rayon threads: {threads}");
        for (name, n_out, n_in) in [("ffn_gate", 8192usize, 3072usize), ("attn_k", 1024, 3072)] {
            let bytes = q4_k_rows(n_out, n_in);
            let bytes_per_row = bytes.len() / n_out;
            let x: Vec<f32> = (0..n_in).map(|i| ((i as f32) * 0.01).sin()).collect();
            let mut xq = Vec::new();
            quantize_q8_act(&x, &mut xq);
            let mut out = vec![0f32; n_out];
            let mb = bytes.len() as f64 / 1e6;
            let reps = (2_000.0 / mb).clamp(20.0, 2000.0) as usize;
            let time = |f: &mut dyn FnMut()| {
                for _ in 0..3 {
                    f();
                }
                let t0 = Instant::now();
                for _ in 0..reps {
                    f();
                }
                t0.elapsed().as_secs_f64() / reps as f64 * 1e6
            };

            let us = time(&mut || {
                out.par_iter_mut().enumerate().for_each(|(i, dst)| {
                    *dst = dot_q4_k_q8(&bytes[i * bytes_per_row..(i + 1) * bytes_per_row], &xq);
                });
            });
            eprintln!(
                "{name:10} rayon per-row          {us:7.0} µs ({:5.1} GB/s)",
                mb / us * 1e3
            );

            for chunk in [16usize, 64, 256] {
                let us = time(&mut || {
                    out.par_chunks_mut(chunk).enumerate().for_each(|(c, dsts)| {
                        for (j, dst) in dsts.iter_mut().enumerate() {
                            let i = c * chunk + j;
                            *dst = dot_q4_k_q8(
                                &bytes[i * bytes_per_row..(i + 1) * bytes_per_row],
                                &xq,
                            );
                        }
                    });
                });
                eprintln!(
                    "{name:10} rayon chunks of {chunk:4}     {us:7.0} µs ({:5.1} GB/s)",
                    mb / us * 1e3
                );
            }

            // Persistent spinning pool: `n` workers spin on an epoch; each
            // job is a row range handed out in chunks from an atomic. The
            // output is a slice of atomics so the prototype stays safe.
            for n in [4usize, 7, 8, 9] {
                use std::sync::atomic::AtomicU32;
                let out_atomic: Vec<AtomicU32> = (0..n_out).map(|_| AtomicU32::new(0)).collect();
                let epoch = AtomicUsize::new(0);
                let next = AtomicUsize::new(n_out);
                let done = AtomicUsize::new(0);
                let stop = AtomicUsize::new(0);
                let chunk = 8usize;
                let work = || loop {
                    let start = next.fetch_add(chunk, Ordering::Relaxed);
                    if start >= n_out {
                        break;
                    }
                    for i in start..(start + chunk).min(n_out) {
                        let v =
                            dot_q4_k_q8(&bytes[i * bytes_per_row..(i + 1) * bytes_per_row], &xq);
                        out_atomic[i].store(v.to_bits(), Ordering::Relaxed);
                    }
                };
                let us = std::thread::scope(|sc| {
                    for _ in 0..n {
                        sc.spawn(|| {
                            let mut seen = 0usize;
                            loop {
                                let e = epoch.load(Ordering::Acquire);
                                if stop.load(Ordering::Relaxed) == 1 {
                                    break;
                                }
                                if e == seen {
                                    std::hint::spin_loop();
                                    continue;
                                }
                                seen = e;
                                work();
                                done.fetch_add(1, Ordering::Release);
                            }
                        });
                    }
                    let mut run = || {
                        next.store(0, Ordering::Relaxed);
                        done.store(0, Ordering::Relaxed);
                        epoch.fetch_add(1, Ordering::Release);
                        work();
                        while done.load(Ordering::Acquire) < n {
                            std::hint::spin_loop();
                        }
                    };
                    let us = time(&mut run);
                    stop.store(1, Ordering::Relaxed);
                    epoch.fetch_add(1, Ordering::Release);
                    us
                });
                for (o, a) in out.iter_mut().zip(&out_atomic) {
                    *o = f32::from_bits(a.load(Ordering::Relaxed));
                }
                eprintln!(
                    "{name:10} spin pool, {n} workers + main {us:7.0} µs ({:5.1} GB/s)",
                    mb / us * 1e3
                );
            }
        }
    }

    /// Prefill cost at the 3B's shapes for a 32-token chunk: the batched
    /// int8 path (GEMM tiles) against the per-row single-dot loop it
    /// replaced, in µs per call and in tokens' worth of weight bytes
    /// per second.
    ///
    ///   cargo test -p aalpaca-quant --release --lib -- --ignored --nocapture prefill_gemm_profile
    #[test]
    #[ignore]
    fn prefill_gemm_profile_3b() {
        use aalpaca_kernels_portable::gemm::gemm_q8_tile_name;
        use rayon::prelude::*;
        use std::time::Instant;
        fn rows(n_out: usize, n_in: usize, bytes_per_block: usize) -> Vec<u8> {
            let bytes_per_row = n_in / 256 * bytes_per_block;
            let mut v: Vec<u8> = (0..n_out * bytes_per_row)
                .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
                .collect();
            if bytes_per_block == 210 {
                for r in 0..n_out {
                    for b in 0..n_in / 256 {
                        let off = r * bytes_per_row + b * 210 + 208;
                        v[off] = 0x00;
                        v[off + 1] = 0x2c;
                    }
                }
            }
            v
        }
        eprintln!("tile: {}", gemm_q8_tile_name());
        let batch = 32usize;
        for (name, n_out, n_in, q6) in [
            ("attn_q (Q4_K)", 3072usize, 3072usize, false),
            ("ffn_gate (Q4_K)", 8192, 3072, false),
            ("ffn_down (Q6_K)", 3072, 8192, true),
        ] {
            let bytes = rows(n_out, n_in, if q6 { 210 } else { 144 });
            let bytes_per_row = bytes.len() / n_out;
            let x: Vec<f32> = (0..batch * n_in)
                .map(|i| ((i as f32) * 0.01).sin())
                .collect();
            let mut out = vec![0f32; batch * n_out];
            let mb = bytes.len() as f64 / 1e6;
            // Best of five passes of four calls: the machine is never
            // quiet, and the minimum is the number least disturbed.
            let reps = 4;
            let time = |f: &mut dyn FnMut()| {
                f();
                let mut best = f64::MAX;
                for _ in 0..5 {
                    let t0 = Instant::now();
                    for _ in 0..reps {
                        f();
                    }
                    best = best.min(t0.elapsed().as_secs_f64() / reps as f64 * 1e6);
                }
                best
            };
            let gemm_us = time(&mut || {
                if q6 {
                    matmul_q6_k_f32_batched(&bytes, n_out, n_in, &x, &mut out, batch);
                } else {
                    matmul_q4_k_f32_batched(&bytes, n_out, n_in, &x, &mut out, batch);
                }
            });
            // The path it replaced: one single-row dot per (row, activation).
            let mut xq: Vec<Vec<Q8Act>> = vec![Vec::new(); batch];
            for (b, xb) in xq.iter_mut().enumerate() {
                quantize_q8_act(&x[b * n_in..(b + 1) * n_in], xb);
            }
            let chunk = row_chunk(bytes_per_row);
            let mut tmp = vec![0f32; n_out * batch];
            let dots_us = time(&mut || {
                tmp.par_chunks_mut(chunk * batch)
                    .zip(bytes.par_chunks(chunk * bytes_per_row))
                    .for_each(|(outs, rws)| {
                        for (row_outs, row) in outs
                            .chunks_exact_mut(batch)
                            .zip(rws.chunks_exact(bytes_per_row))
                        {
                            for (o, xb) in row_outs.iter_mut().zip(&xq) {
                                *o = if q6 {
                                    dot_q6_k_q8(row, xb)
                                } else {
                                    dot_q4_k_q8(row, xb)
                                };
                            }
                        }
                    });
            });
            // The exact f32 batched path, for the record.
            let exact_us = time(&mut || {
                if q6 {
                    matmul_q6_k_exact_batched(&bytes, n_out, n_in, &x, &mut out, batch);
                } else {
                    matmul_q4_k_exact_batched(&bytes, n_out, n_in, &x, &mut out, batch);
                }
            });
            eprintln!(
                "{name:18} {mb:5.1} MB × {batch} tokens: gemm {gemm_us:7.0} µs ({:5.1} µs/token)   single dots {dots_us:7.0} µs ({:5.1} µs/token)   f32 batched {exact_us:7.0} µs ({:5.1} µs/token)",
                gemm_us / batch as f64,
                dots_us / batch as f64,
                exact_us / batch as f64
            );
        }
    }

    /// The batched int8 driver's parts at the 3B's shapes for a 32-token
    /// chunk, each the old way and the new: the activation pack (scalar
    /// quantiser, serial; vector quantiser, serial; vector, parallel over
    /// blocks), the GEMM alone into a `[n_out][batch]` temporary, the
    /// transpose (row-major; parallel over batch rows), the GEMM with the
    /// output written from its tasks, and the whole call.
    ///
    ///   cargo test -p aalpaca-quant --release --lib -- --ignored --nocapture prefill_driver_profile
    #[test]
    #[ignore]
    fn prefill_driver_profile_3b() {
        use aalpaca_kernels_portable::matmul::quantize_q8_act_scalar;
        use rayon::prelude::*;
        use std::time::Instant;
        eprintln!("rayon threads: {}", rayon::current_num_threads());
        let batch = 32usize;
        let time = |f: &mut dyn FnMut()| {
            f();
            let mut best = f64::MAX;
            for _ in 0..7 {
                let t0 = Instant::now();
                for _ in 0..4 {
                    f();
                }
                best = best.min(t0.elapsed().as_secs_f64() / 4.0 * 1e6);
            }
            best
        };
        // `Q8ActPanel::pack` as it was: scalar quantiser per activation,
        // scattered into a fresh panel.
        let old_pack = |x: &[f32], n_in: usize, n_act: usize| {
            let mut p = Q8ActPanel::zeroed(n_in, n_act);
            let n_slots = p.n_slots;
            let mut xq = Vec::new();
            for a in 0..n_act {
                quantize_q8_act_scalar(&x[a * n_in..(a + 1) * n_in], &mut xq);
                for (b, blk) in xq.iter().enumerate() {
                    let slot = b * n_slots + a;
                    p.d[slot] = blk.d;
                    p.sum[slot] = blk.sum;
                    p.q[slot * 32..(slot + 1) * 32].copy_from_slice(&blk.q);
                    let pair_base = (b * n_slots + (a & !1)) * 32;
                    for seg in 0..4 {
                        let dst = pair_base + seg * 16 + (a & 1) * 8;
                        p.q_pairs[dst..dst + 8].copy_from_slice(&blk.q[seg * 8..seg * 8 + 8]);
                    }
                }
            }
            p
        };
        for (name, kind, n_out, n_in) in [
            ("attn_q (Q4_K)", Int8Kind::Q4_K, 3072usize, 3072usize),
            ("ffn_gate (Q4_K)", Int8Kind::Q4_K, 8192, 3072),
            ("ffn_down (Q6_K)", Int8Kind::Q6_K, 3072, 8192),
        ] {
            let bytes = int8_rows(kind, n_out, n_in, 1);
            let bytes_per_row = bytes.len() / n_out;
            let gemm = kind.kernels().1;
            let x: Vec<f32> = (0..batch * n_in)
                .map(|i| ((i as f32) * 0.01).sin())
                .collect();
            let pack_old = time(&mut || {
                std::hint::black_box(old_pack(&x, n_in, batch));
            });
            let pack_serial = time(&mut || {
                std::hint::black_box(Q8ActPanel::pack(&x, n_in, batch));
            });
            let pack_par = time(&mut || {
                std::hint::black_box(pack_panel(&x, n_in, batch));
            });
            let panel = pack_panel(&x, n_in, batch);
            let chunk = row_chunk(bytes_per_row);
            let mut tmp = vec![0f32; n_out * batch];
            let gemm_only = time(&mut || {
                tmp.par_chunks_mut(chunk * batch)
                    .zip(bytes.par_chunks(chunk * bytes_per_row))
                    .for_each(|(outs, rows)| gemm(rows, rows.len() / bytes_per_row, &panel, outs));
            });
            let mut out = vec![0f32; n_out * batch];
            let tr_old = time(&mut || {
                for i in 0..n_out {
                    for b in 0..batch {
                        out[b * n_out + i] = tmp[i * batch + b];
                    }
                }
            });
            let tr_new = time(&mut || transpose_rows_to_batch(&tmp, &mut out, n_out, batch));
            let stripes = time(&mut || {
                gemm_targets(
                    &panel,
                    vec![GemmTarget {
                        gemm,
                        bytes: &bytes,
                        n_out,
                        out: &mut out,
                    }],
                )
            });
            let whole_old = time(&mut || {
                let p = old_pack(&x, n_in, batch);
                let mut tmp = vec![0f32; n_out * batch];
                tmp.par_chunks_mut(chunk * batch)
                    .zip(bytes.par_chunks(chunk * bytes_per_row))
                    .for_each(|(outs, rows)| gemm(rows, rows.len() / bytes_per_row, &p, outs));
                for i in 0..n_out {
                    for b in 0..batch {
                        out[b * n_out + i] = tmp[i * batch + b];
                    }
                }
            });
            let whole_new =
                time(&mut || kind.matmul_batched(&bytes, n_out, n_in, &x, &mut out, batch));
            // The alternative: parallel pack, GEMM into a temporary, the
            // transpose parallel over batch rows.
            let whole_tr = time(&mut || {
                let p = pack_panel(&x, n_in, batch);
                let mut tmp = vec![0f32; n_out * batch];
                tmp.par_chunks_mut(chunk * batch)
                    .zip(bytes.par_chunks(chunk * bytes_per_row))
                    .for_each(|(outs, rows)| gemm(rows, rows.len() / bytes_per_row, &p, outs));
                transpose_rows_to_batch(&tmp, &mut out, n_out, batch);
            });
            let whole_serial_pack = time(&mut || {
                let p = Q8ActPanel::pack(&x, n_in, batch);
                gemm_targets(
                    &p,
                    vec![GemmTarget {
                        gemm,
                        bytes: &bytes,
                        n_out,
                        out: &mut out,
                    }],
                )
            });
            eprintln!(
                "{name:16} pack {pack_old:5.0} / {pack_serial:4.0} / {pack_par:4.0} µs (old / vector serial / vector parallel)   gemm {gemm_only:5.0} µs   transpose {tr_old:5.0} / {tr_new:4.0} µs (old / by batch row)   gemm writing out {stripes:5.0} µs"
            );
            eprintln!(
                "{name:16} whole call: old {whole_old:5.0} µs, new {whole_new:5.0} µs; with the transpose pass instead {whole_tr:5.0} µs; with the serial pack {whole_serial_pack:5.0} µs"
            );
        }
    }

    /// The CPU ceiling on this machine: read bandwidth over a 4 GB
    /// buffer (a plain sum, every pool thread), and the bytes per second
    /// the int8 Q4_K dot reaches on the Llama 3.1 8B's `ffn_gate` /
    /// `ffn_up` shape (14336 rows of 4096), single-thread and through the
    /// parallel entry point. "hot" is one 33 MB matrix (cache-resident on
    /// a large L3); "streaming" cycles through 32 distinct copies (1 GB),
    /// which is what decode does. Decode speed reads as a fraction of
    /// the streaming number.
    ///
    ///   cargo test -p aalpaca-quant --release --lib -- --ignored --nocapture cpu_ceiling
    #[test]
    #[ignore]
    fn cpu_ceiling_8b() {
        use rayon::prelude::*;
        use std::time::Instant;
        let threads = rayon::current_num_threads();
        eprintln!("rayon threads: {threads}");
        let best_of = |passes: usize, f: &mut dyn FnMut()| {
            f();
            let mut best = f64::MAX;
            for _ in 0..passes {
                let t0 = Instant::now();
                f();
                best = best.min(t0.elapsed().as_secs_f64());
            }
            best
        };

        // Read bandwidth: 4 GB of u64, summed by every thread.
        let words = (4usize << 30) / 8;
        let mut buf = vec![0u64; words];
        buf.par_chunks_mut(1 << 16).enumerate().for_each(|(i, c)| {
            for (j, w) in c.iter_mut().enumerate() {
                *w = (i * 65536 + j) as u64;
            }
        });
        let mut total = 0u64;
        let secs = best_of(5, &mut || {
            total = buf
                .par_chunks(1 << 16)
                .map(|c| c.iter().fold(0u64, |a, &w| a.wrapping_add(w)))
                .reduce(|| 0, |a, b| a.wrapping_add(b));
        });
        std::hint::black_box(total);
        eprintln!(
            "read bandwidth, 4 GB sum, {threads} threads: {:6.1} GB/s",
            (words * 8) as f64 / secs / 1e9
        );
        drop(buf);

        // Q4_K int8 dot at 14336 × 4096.
        let (n_out, n_in) = (14336usize, 4096usize);
        let bytes_per_row = n_in / 256 * 144;
        let copies = 32usize;
        let mut mats: Vec<Vec<u8>> = (0..copies)
            .into_par_iter()
            .map(|c| {
                let mut v: Vec<u8> = (0..n_out * bytes_per_row)
                    .map(|i| ((i + c * 7919).wrapping_mul(2654435761) >> 13) as u8)
                    .collect();
                // Finite, ordinary f16 d and dmin.
                for blk in v.chunks_exact_mut(144) {
                    blk[0..4].copy_from_slice(&[0x00, 0x2c, 0x00, 0x28]);
                }
                v
            })
            .collect();
        let mb = (n_out * bytes_per_row) as f64 / 1e6;
        let x: Vec<f32> = (0..n_in).map(|i| ((i as f32) * 0.01).sin()).collect();
        let mut xq = Vec::new();
        quantize_q8_act(&x, &mut xq);
        let mut out = vec![0f32; n_out];
        let single = |m: &[u8], out: &mut [f32]| {
            for (o, row) in out.iter_mut().zip(m.chunks_exact(bytes_per_row)) {
                *o = dot_q4_k_q8(row, &xq);
            }
        };
        let hot_one = best_of(5, &mut || single(&mats[0], &mut out));
        let hot_all = best_of(20, &mut || {
            matmul_q4_k_f32(&mats[0], n_out, n_in, &x, &mut out)
        });
        let stream_one = best_of(2, &mut || {
            for m in &mats {
                single(m, &mut out);
            }
        }) / copies as f64;
        let stream_all = best_of(5, &mut || {
            for m in &mats {
                matmul_q4_k_f32(m, n_out, n_in, &x, &mut out);
            }
        }) / copies as f64;
        std::hint::black_box(&out);
        let gbs = |s: f64| mb / s / 1e3;
        eprintln!(
            "Q4_K int8 dot, 14336x4096 ({mb:.1} MB): hot 1 thread {:6.1} GB/s, hot {threads} threads {:6.1} GB/s",
            gbs(hot_one),
            gbs(hot_all)
        );
        eprintln!(
            "Q4_K int8 dot, streaming {copies} copies ({:.2} GB): 1 thread {:6.1} GB/s, {threads} threads {:6.1} GB/s",
            mb * copies as f64 / 1e3,
            gbs(stream_one),
            gbs(stream_all)
        );
        mats.clear();
    }

    /// Decode through a synthetic Llama 3.1 8B layer stack: 32 layers of
    /// the seven matmuls at the 8B's shapes (Q4_K Q/K/O/gate/up, Q6_K V
    /// and down; 4.5 GB, so every token streams from memory), one token
    /// at a time, as seven calls per layer and as the fused drivers'
    /// four (Q/K/V, O, gate/up, down). Alternating passes, best of each.
    ///
    ///   cargo test -p aalpaca-quant --release --lib -- --ignored --nocapture cpu_ceiling_8b_layer_stack
    #[test]
    #[ignore]
    fn cpu_ceiling_8b_layer_stack() {
        use rayon::prelude::*;
        use std::time::Instant;
        let threads = rayon::current_num_threads();
        let (n_embd, kv, ffn, n_layers) = (4096usize, 1024usize, 14336usize, 32usize);
        let shapes = [
            (Int8Kind::Q4_K, n_embd, n_embd), // q
            (Int8Kind::Q4_K, kv, n_embd),     // k
            (Int8Kind::Q6_K, kv, n_embd),     // v
            (Int8Kind::Q4_K, n_embd, n_embd), // o
            (Int8Kind::Q4_K, ffn, n_embd),    // gate
            (Int8Kind::Q4_K, ffn, n_embd),    // up
            (Int8Kind::Q6_K, n_embd, ffn),    // down
        ];
        let layers: Vec<Vec<Vec<u8>>> = (0..n_layers)
            .into_par_iter()
            .map(|l| {
                shapes
                    .iter()
                    .enumerate()
                    .map(|(i, &(k, n_out, n_in))| int8_rows(k, n_out, n_in, l * 7 + i))
                    .collect()
            })
            .collect();
        let total: usize = layers.iter().flatten().map(|w| w.len()).sum();
        let x: Vec<f32> = (0..ffn).map(|i| ((i as f32) * 0.01).sin()).collect();
        let mut outs: Vec<Vec<f32>> = shapes.iter().map(|&(_, n, _)| vec![0f32; n]).collect();
        let separate = |outs: &mut Vec<Vec<f32>>| {
            for l in &layers {
                for (i, &(k, n_out, n_in)) in shapes.iter().enumerate() {
                    k.matmul(&l[i], n_out, n_in, &x[..n_in], &mut outs[i]);
                }
            }
        };
        let fused = |outs: &mut Vec<Vec<f32>>| {
            for l in &layers {
                let [q, k, v, o, gate, up, down] = &mut outs[..] else {
                    unreachable!()
                };
                let mut qkv = [
                    Q8Target {
                        kind: shapes[0].0,
                        bytes: &l[0],
                        n_out: shapes[0].1,
                        out: q,
                    },
                    Q8Target {
                        kind: shapes[1].0,
                        bytes: &l[1],
                        n_out: shapes[1].1,
                        out: k,
                    },
                    Q8Target {
                        kind: shapes[2].0,
                        bytes: &l[2],
                        n_out: shapes[2].1,
                        out: v,
                    },
                ];
                matmul_q8act_many(&x[..n_embd], n_embd, &mut qkv);
                shapes[3].0.matmul(&l[3], n_embd, n_embd, &x[..n_embd], o);
                let mut gu = [
                    Q8Target {
                        kind: shapes[4].0,
                        bytes: &l[4],
                        n_out: ffn,
                        out: gate,
                    },
                    Q8Target {
                        kind: shapes[5].0,
                        bytes: &l[5],
                        n_out: ffn,
                        out: up,
                    },
                ];
                matmul_q8act_many(&x[..n_embd], n_embd, &mut gu);
                shapes[6].0.matmul(&l[6], n_embd, ffn, &x[..ffn], down);
            }
        };
        separate(&mut outs);
        fused(&mut outs);
        let (mut best_sep, mut best_fused) = (f64::MAX, f64::MAX);
        for _ in 0..5 {
            let t0 = Instant::now();
            separate(&mut outs);
            best_sep = best_sep.min(t0.elapsed().as_secs_f64());
            let t0 = Instant::now();
            fused(&mut outs);
            best_fused = best_fused.min(t0.elapsed().as_secs_f64());
        }
        std::hint::black_box(&outs);
        let gb = total as f64 / 1e9;
        eprintln!(
            "8B layer stack ({gb:.2} GB, {threads} threads): seven calls a layer {:6.1} ms/token ({:5.1} GB/s), fused four {:6.1} ms/token ({:5.1} GB/s)",
            best_sep * 1e3,
            gb / best_sep,
            best_fused * 1e3,
            gb / best_fused
        );
    }

    fn build_q4_k_row_bytes(rows: usize, blocks: usize) -> Vec<u8> {
        use crate::q4_k;
        let mut out = Vec::with_capacity(rows * blocks * 144);
        for r in 0..rows {
            for b in 0..blocks {
                // Reproduce the layout the kernel test uses, so the reference
                // is exactly `q4_k::dequantize`.
                let d = 0.01 * (b as f32 + 1.0 + r as f32);
                let dmin = 0.005 * (b as f32 + 1.0 + r as f32 * 0.5);
                let mut scales_sb = [0u8; 8];
                let mut mins_sb = [0u8; 8];
                for j in 0..8 {
                    scales_sb[j] = (((r * 13 + b * 17 + j * 5) % 60) + 1) as u8;
                    mins_sb[j] = ((r * 7 + b * 11 + j * 13) % 32) as u8;
                }
                let mut qs = [0u8; 128];
                for (i, q) in qs.iter_mut().enumerate() {
                    let lo = ((r * 31 + b * 41 + i * 3) % 16) as u8;
                    let hi = ((r * 17 + b * 23 + i * 7) % 16) as u8;
                    *q = lo | (hi << 4);
                }
                let block = q4_k_block_bytes(d, dmin, scales_sb, mins_sb, qs);
                out.extend(block);
            }
        }
        let _ = q4_k::dequantize;
        out
    }

    fn q4_k_block_bytes(
        d: f32,
        dmin: f32,
        scales_sb: [u8; 8],
        mins_sb: [u8; 8],
        qs: [u8; 128],
    ) -> [u8; 144] {
        let mut out = [0u8; 144];
        out[0..2].copy_from_slice(&half::f16::from_f32(d).to_bits().to_le_bytes());
        out[2..4].copy_from_slice(&half::f16::from_f32(dmin).to_bits().to_le_bytes());
        let s = &mut out[4..16];
        for j in 0..4 {
            s[j] = scales_sb[j] & 0x3F;
            s[j + 4] = mins_sb[j] & 0x3F;
        }
        for j in 4..8 {
            s[j + 4] = (scales_sb[j] & 0x0F) | ((mins_sb[j] & 0x0F) << 4);
            s[j - 4] |= ((scales_sb[j] >> 4) & 0x03) << 6;
            s[j] |= ((mins_sb[j] >> 4) & 0x03) << 6;
        }
        out[16..144].copy_from_slice(&qs);
        out
    }

    fn reference_matmul_q4_k(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32]) -> Vec<f32> {
        let mut deq = vec![0f32; n_out * n_in];
        crate::q4_k::dequantize(bytes, &mut deq);
        let mut out = vec![0f32; n_out];
        for i in 0..n_out {
            let row = &deq[i * n_in..(i + 1) * n_in];
            out[i] = row.iter().zip(x).map(|(&w, &v)| w * v).sum();
        }
        out
    }

    #[test]
    fn matmul_q4_k_matches_reference() {
        let n_out = 4;
        let n_in = 512; // 2 blocks per row
        let bytes = build_q4_k_row_bytes(n_out, n_in / 256);
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32) * 0.0007 - 0.5).collect();
        let mut got = vec![0f32; n_out];
        matmul_q4_k_exact(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul_q4_k(&bytes, n_out, n_in, &x);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            let rel = (g - e).abs() / denom;
            assert!(rel < 1e-3, "row {i}: got {g} vs expect {e}, rel {rel}");
        }
    }

    #[test]
    fn matmul_q4_k_parallel_path_matches() {
        let n_out = 512;
        let n_in = 256;
        let bytes = build_q4_k_row_bytes(n_out, n_in / 256);
        let x: Vec<f32> = (0..n_in).map(|i| ((i as f32) * 0.01).cos()).collect();
        let mut got = vec![0f32; n_out];
        matmul_q4_k_exact(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul_q4_k(&bytes, n_out, n_in, &x);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-3, "row {i}: {g} vs {e}");
        }
    }

    /// Helper: run the unbatched matmul B times into separate output
    /// slices and concatenate. That's the *semantic* definition of
    /// the batched matmul; the implementation may amortize work, but
    /// every output element must match this serial-reference.
    fn batched_reference_q4_k(
        bytes: &[u8],
        n_out: usize,
        n_in: usize,
        x: &[f32],
        batch: usize,
        single: fn(&[u8], usize, usize, &[f32], &mut [f32]),
    ) -> Vec<f32> {
        let mut out = vec![0f32; batch * n_out];
        for b in 0..batch {
            let x_b = &x[b * n_in..(b + 1) * n_in];
            let mut row_out = vec![0f32; n_out];
            single(bytes, n_out, n_in, x_b, &mut row_out);
            out[b * n_out..(b + 1) * n_out].copy_from_slice(&row_out);
        }
        out
    }

    /// Each Q4_K batched path must agree with its own single-row path
    /// run once per batch element, to rounding.
    #[test]
    fn matmul_q4_k_batched_matches_sequential_for_batch_of_four() {
        let n_out = 8;
        let n_in = 256; // one block
        let bytes = build_q4_k_row_bytes(n_out, n_in / 256);
        let batch = 4;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| ((i as f32) * 0.0033).sin())
            .collect();

        let mut got = vec![0f32; batch * n_out];
        matmul_q4_k_exact_batched(&bytes, n_out, n_in, &x, &mut got, batch);
        let expect = batched_reference_q4_k(&bytes, n_out, n_in, &x, batch, matmul_q4_k_exact);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!(
                (g - e).abs() / denom < 1e-3,
                "exact elem {i}: got {g} vs expect {e}"
            );
        }

        let mut got = vec![0f32; batch * n_out];
        matmul_q4_k_q8act_batched(&bytes, n_out, n_in, &x, &mut got, batch);
        let expect = batched_reference_q4_k(&bytes, n_out, n_in, &x, batch, matmul_q4_k_q8act);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-5, "int8 elem {i}: {g} vs {e}");
        }
    }

    /// The int8 Q4_K path is off from the exact product by the
    /// activation rounding only: `Σ |w| · d/2` per 32-wide block, `w`
    /// the dequantized weights.
    #[test]
    fn matmul_q4_k_int8_path_is_within_activation_rounding() {
        let n_out = 8;
        let n_in = 512;
        let bytes = build_q4_k_row_bytes(n_out, n_in / 256);
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32 * 0.37).sin() * 0.8).collect();
        let mut got = vec![0f32; n_out];
        matmul_q4_k_q8act(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul_q4_k(&bytes, n_out, n_in, &x);
        let mut deq = vec![0f32; n_out * n_in];
        crate::q4_k::dequantize(&bytes, &mut deq);
        for i in 0..n_out {
            let w = &deq[i * n_in..(i + 1) * n_in];
            let mut bound = 0f32;
            for (blk, xs) in x.chunks_exact(32).enumerate() {
                let amax = xs.iter().fold(0f32, |m, &v| m.max(v.abs()));
                let half_step = amax / 127.0 / 2.0;
                bound += w[blk * 32..(blk + 1) * 32]
                    .iter()
                    .map(|v| v.abs())
                    .sum::<f32>()
                    * half_step;
            }
            assert!(
                (got[i] - expect[i]).abs() <= bound + 1e-4,
                "row {i}: {} vs {} exceeds bound {bound}",
                got[i],
                expect[i]
            );
        }
    }

    #[test]
    fn matmul_q4_k_batched_size_one_matches_unbatched() {
        let n_out = 4;
        let n_in = 256;
        let bytes = build_q4_k_row_bytes(n_out, 1);
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32) * 0.0007 - 0.5).collect();

        // A batch of one takes the single-row path, whichever path the
        // switch selects (both calls see the same setting: no unit test
        // flips it).
        let mut un = vec![0f32; n_out];
        matmul_q4_k_f32(&bytes, n_out, n_in, &x, &mut un);

        let mut batched = vec![0f32; n_out];
        matmul_q4_k_f32_batched(&bytes, n_out, n_in, &x, &mut batched, 1);
        assert_eq!(un, batched);
    }

    #[test]
    fn matmul_q4_k_batched_eight_sessions_512_outputs_agreement() {
        let n_out = 512;
        let n_in = 256;
        let bytes = build_q4_k_row_bytes(n_out, n_in / 256);
        let batch = 8;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| (i as f32 * 0.001).cos())
            .collect();

        let mut got = vec![0f32; batch * n_out];
        matmul_q4_k_exact_batched(&bytes, n_out, n_in, &x, &mut got, batch);
        let expect = batched_reference_q4_k(&bytes, n_out, n_in, &x, batch, matmul_q4_k_exact);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-3, "exact elem {i}: {g} vs {e}");
        }

        let mut got = vec![0f32; batch * n_out];
        matmul_q4_k_q8act_batched(&bytes, n_out, n_in, &x, &mut got, batch);
        let expect = batched_reference_q4_k(&bytes, n_out, n_in, &x, batch, matmul_q4_k_q8act);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-5, "int8 elem {i}: {g} vs {e}");
        }
    }

    fn batched_reference_q8_0(
        bytes: &[u8],
        n_out: usize,
        n_in: usize,
        x: &[f32],
        batch: usize,
        single: fn(&[u8], usize, usize, &[f32], &mut [f32]),
    ) -> Vec<f32> {
        let mut out = vec![0f32; batch * n_out];
        for b in 0..batch {
            let x_b = &x[b * n_in..(b + 1) * n_in];
            let mut row_out = vec![0f32; n_out];
            single(bytes, n_out, n_in, x_b, &mut row_out);
            out[b * n_out..(b + 1) * n_out].copy_from_slice(&row_out);
        }
        out
    }

    /// Each Q8_0 batched path must agree with its own single-row path
    /// run once per batch element, to rounding (the int8 tile sums a
    /// row's blocks in a different order from the single-row dot).
    #[test]
    fn matmul_q8_0_batched_matches_sequential() {
        let n_out = 16;
        let n_in = 64;
        let bytes = build_q8_0_row_bytes(n_out, n_in / 32);
        let batch = 4;
        let x: Vec<f32> = (0..batch * n_in).map(|i| i as f32 * 0.013 - 0.2).collect();

        let mut got = vec![0f32; batch * n_out];
        matmul_q8_0_exact_batched(&bytes, n_out, n_in, &x, &mut got, batch);
        let expect = batched_reference_q8_0(&bytes, n_out, n_in, &x, batch, matmul_q8_0_exact);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-4, "exact elem {i}: {g} vs {e}");
        }

        // The int8 tile sums a row's blocks in a different order from
        // the single-row dot, so this is to rounding, not to the bit.
        let mut got = vec![0f32; batch * n_out];
        matmul_q8_0_q8act_batched(&bytes, n_out, n_in, &x, &mut got, batch);
        let expect = batched_reference_q8_0(&bytes, n_out, n_in, &x, batch, matmul_q8_0_q8act);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-5, "int8 elem {i}: {g} vs {e}");
        }
    }

    fn q3_k_block_bytes(d: f32, hmask: [u8; 32], qs: [u8; 64], scales: [u8; 16]) -> [u8; 110] {
        let mut out = [0u8; 110];
        out[0..32].copy_from_slice(&hmask);
        out[32..96].copy_from_slice(&qs);
        let packed = &mut out[96..108];
        for i in 0..16 {
            let low_nibble = scales[i] & 0x0F;
            let high_2 = (scales[i] >> 4) & 0x03;
            let low_byte_idx = i % 8;
            if i < 8 {
                packed[low_byte_idx] |= low_nibble;
            } else {
                packed[low_byte_idx] |= low_nibble << 4;
            }
            let high_byte_idx = 8 + (i % 4);
            let high_shift = (i / 4) * 2;
            packed[high_byte_idx] |= high_2 << high_shift;
        }
        out[108..110].copy_from_slice(&half::f16::from_f32(d).to_bits().to_le_bytes());
        out
    }

    fn build_q3_k_row_bytes(rows: usize, blocks: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(rows * blocks * 110);
        for r in 0..rows {
            for b in 0..blocks {
                let d = 0.005 * (b as f32 + 1.0 + r as f32 * 0.5);
                let mut hmask = [0u8; 32];
                for (i, h) in hmask.iter_mut().enumerate() {
                    *h = ((r * 19 + b * 29 + i * 37) % 256) as u8;
                }
                let mut qs = [0u8; 64];
                for (i, q) in qs.iter_mut().enumerate() {
                    *q = ((r * 31 + b * 41 + i * 13) % 256) as u8;
                }
                let mut scales = [0u8; 16];
                for (i, s) in scales.iter_mut().enumerate() {
                    *s = ((r * 7 + b * 11 + i * 17) % 64) as u8;
                }
                out.extend(q3_k_block_bytes(d, hmask, qs, scales));
            }
        }
        out
    }

    fn reference_matmul_q3_k(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32]) -> Vec<f32> {
        let mut deq = vec![0f32; n_out * n_in];
        crate::q3_k::dequantize(bytes, &mut deq);
        let mut out = vec![0f32; n_out];
        for i in 0..n_out {
            let row = &deq[i * n_in..(i + 1) * n_in];
            out[i] = row.iter().zip(x).map(|(&w, &v)| w * v).sum();
        }
        out
    }

    #[test]
    fn matmul_q3_k_matches_reference() {
        let n_out = 4;
        let n_in = 512;
        let bytes = build_q3_k_row_bytes(n_out, n_in / 256);
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32) * 0.0007 - 0.5).collect();
        let mut got = vec![0f32; n_out];
        matmul_q3_k_f32(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul_q3_k(&bytes, n_out, n_in, &x);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            let rel = (g - e).abs() / denom;
            assert!(rel < 1e-3, "row {i}: got {g} vs expect {e}, rel {rel}");
        }
    }

    #[test]
    fn matmul_q3_k_parallel_path_matches() {
        let n_out = 512;
        let n_in = 256;
        let bytes = build_q3_k_row_bytes(n_out, n_in / 256);
        let x: Vec<f32> = (0..n_in).map(|i| ((i as f32) * 0.01).cos()).collect();
        let mut got = vec![0f32; n_out];
        matmul_q3_k_f32(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul_q3_k(&bytes, n_out, n_in, &x);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-3, "row {i}: {g} vs {e}");
        }
    }

    fn build_q5_k_row_bytes(rows: usize, blocks: usize) -> Vec<u8> {
        use crate::q5_k;
        let mut out = Vec::with_capacity(rows * blocks * 176);
        for r in 0..rows {
            for b in 0..blocks {
                let d = 0.01 * (b as f32 + 1.0 + r as f32);
                let dmin = 0.005 * (b as f32 + 1.0 + r as f32 * 0.5);
                let mut scales_sb = [0u8; 8];
                let mut mins_sb = [0u8; 8];
                for j in 0..8 {
                    scales_sb[j] = (((r * 13 + b * 17 + j * 5) % 60) + 1) as u8;
                    mins_sb[j] = ((r * 7 + b * 11 + j * 13) % 32) as u8;
                }
                let mut qh = [0u8; 32];
                for (i, h) in qh.iter_mut().enumerate() {
                    *h = ((r * 19 + b * 29 + i * 37) % 256) as u8;
                }
                let mut qs = [0u8; 128];
                for (i, q) in qs.iter_mut().enumerate() {
                    let lo = ((r * 31 + b * 41 + i * 3) % 16) as u8;
                    let hi = ((r * 17 + b * 23 + i * 7) % 16) as u8;
                    *q = lo | (hi << 4);
                }
                let block = q5_k_block_bytes(d, dmin, scales_sb, mins_sb, qh, qs);
                out.extend(block);
            }
        }
        let _ = q5_k::dequantize;
        out
    }

    fn q5_k_block_bytes(
        d: f32,
        dmin: f32,
        scales_sb: [u8; 8],
        mins_sb: [u8; 8],
        qh: [u8; 32],
        qs: [u8; 128],
    ) -> [u8; 176] {
        let mut out = [0u8; 176];
        out[0..2].copy_from_slice(&half::f16::from_f32(d).to_bits().to_le_bytes());
        out[2..4].copy_from_slice(&half::f16::from_f32(dmin).to_bits().to_le_bytes());
        let s = &mut out[4..16];
        for j in 0..4 {
            s[j] = scales_sb[j] & 0x3F;
            s[j + 4] = mins_sb[j] & 0x3F;
        }
        for j in 4..8 {
            s[j + 4] = (scales_sb[j] & 0x0F) | ((mins_sb[j] & 0x0F) << 4);
            s[j - 4] |= ((scales_sb[j] >> 4) & 0x03) << 6;
            s[j] |= ((mins_sb[j] >> 4) & 0x03) << 6;
        }
        out[16..48].copy_from_slice(&qh);
        out[48..176].copy_from_slice(&qs);
        out
    }

    fn reference_matmul_q5_k(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32]) -> Vec<f32> {
        let mut deq = vec![0f32; n_out * n_in];
        crate::q5_k::dequantize(bytes, &mut deq);
        let mut out = vec![0f32; n_out];
        for i in 0..n_out {
            let row = &deq[i * n_in..(i + 1) * n_in];
            out[i] = row.iter().zip(x).map(|(&w, &v)| w * v).sum();
        }
        out
    }

    #[test]
    fn matmul_q5_k_matches_reference() {
        let n_out = 4;
        let n_in = 512;
        let bytes = build_q5_k_row_bytes(n_out, n_in / 256);
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32) * 0.0007 - 0.5).collect();
        let mut got = vec![0f32; n_out];
        matmul_q5_k_f32(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul_q5_k(&bytes, n_out, n_in, &x);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            let rel = (g - e).abs() / denom;
            assert!(rel < 1e-3, "row {i}: got {g} vs expect {e}, rel {rel}");
        }
    }

    #[test]
    fn matmul_q5_k_parallel_path_matches() {
        let n_out = 512;
        let n_in = 256;
        let bytes = build_q5_k_row_bytes(n_out, n_in / 256);
        let x: Vec<f32> = (0..n_in).map(|i| ((i as f32) * 0.01).cos()).collect();
        let mut got = vec![0f32; n_out];
        matmul_q5_k_f32(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul_q5_k(&bytes, n_out, n_in, &x);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-3, "row {i}: {g} vs {e}");
        }
    }

    fn build_q6_k_row_bytes(rows: usize, blocks: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(rows * blocks * 210);
        for r in 0..rows {
            for b in 0..blocks {
                let mut block = [0u8; 210];
                // ql: 128 bytes
                for i in 0..128 {
                    let lo = ((r * 31 + b * 41 + i * 3) % 16) as u8;
                    let hi = ((r * 17 + b * 23 + i * 7) % 16) as u8;
                    block[i] = lo | (hi << 4);
                }
                // qh: 64 bytes
                for i in 0..64 {
                    block[128 + i] = ((r * 13 + b * 29 + i * 5) % 256) as u8;
                }
                // i8 scales: 16 bytes
                for i in 0..16 {
                    let v = (((r * 7 + b * 11 + i * 13) % 127) as i32 - 64) as i8;
                    block[192 + i] = v as u8;
                }
                // f16 d
                let d = 0.005 * (b as f32 + 1.0 + r as f32 * 0.5);
                let d_bits = half::f16::from_f32(d).to_bits().to_le_bytes();
                block[208..210].copy_from_slice(&d_bits);
                out.extend(&block);
            }
        }
        out
    }

    fn reference_matmul_q6_k(bytes: &[u8], n_out: usize, n_in: usize, x: &[f32]) -> Vec<f32> {
        let mut deq = vec![0f32; n_out * n_in];
        crate::q6_k::dequantize(bytes, &mut deq);
        let mut out = vec![0f32; n_out];
        for i in 0..n_out {
            let row = &deq[i * n_in..(i + 1) * n_in];
            out[i] = row.iter().zip(x).map(|(&w, &v)| w * v).sum();
        }
        out
    }

    #[test]
    fn matmul_q6_k_matches_reference() {
        let n_out = 4;
        let n_in = 512;
        let bytes = build_q6_k_row_bytes(n_out, n_in / 256);
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32) * 0.0007 - 0.5).collect();
        let mut got = vec![0f32; n_out];
        matmul_q6_k_exact(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul_q6_k(&bytes, n_out, n_in, &x);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            let rel = (g - e).abs() / denom;
            assert!(rel < 1e-3, "row {i}: got {g} vs expect {e}, rel {rel}");
        }
    }

    #[test]
    fn matmul_q6_k_parallel_path_matches() {
        let n_out = 512;
        let n_in = 256;
        let bytes = build_q6_k_row_bytes(n_out, n_in / 256);
        let x: Vec<f32> = (0..n_in).map(|i| ((i as f32) * 0.01).cos()).collect();
        let mut got = vec![0f32; n_out];
        matmul_q6_k_exact(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul_q6_k(&bytes, n_out, n_in, &x);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-3, "row {i}: {g} vs {e}");
        }
    }

    /// The int8 Q6_K path is off from the exact product by the
    /// activation rounding only: `Σ |w| · d/2` per 32-wide block.
    #[test]
    fn matmul_q6_k_int8_path_is_within_activation_rounding() {
        let n_out = 8;
        let n_in = 512;
        let bytes = build_q6_k_row_bytes(n_out, n_in / 256);
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32 * 0.37).sin() * 0.8).collect();
        let mut got = vec![0f32; n_out];
        matmul_q6_k_q8act(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul_q6_k(&bytes, n_out, n_in, &x);
        let mut deq = vec![0f32; n_out * n_in];
        crate::q6_k::dequantize(&bytes, &mut deq);
        for i in 0..n_out {
            let w = &deq[i * n_in..(i + 1) * n_in];
            let mut bound = 0f32;
            for (blk, xs) in x.chunks_exact(32).enumerate() {
                let amax = xs.iter().fold(0f32, |m, &v| m.max(v.abs()));
                let half_step = amax / 127.0 / 2.0;
                bound += w[blk * 32..(blk + 1) * 32]
                    .iter()
                    .map(|v| v.abs())
                    .sum::<f32>()
                    * half_step;
            }
            assert!(
                (got[i] - expect[i]).abs() <= bound + 1e-4,
                "row {i}: {} vs {} exceeds bound {bound}",
                got[i],
                expect[i]
            );
        }
    }

    /// Each Q6_K batched path must agree with its own single-row path
    /// run once per batch element, to rounding.
    #[test]
    fn matmul_q6_k_batched_matches_sequential() {
        let n_out = 16;
        let n_in = 512;
        let bytes = build_q6_k_row_bytes(n_out, n_in / 256);
        let batch = 4;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| ((i as f32) * 0.0033).sin())
            .collect();

        let single = |f: fn(&[u8], usize, usize, &[f32], &mut [f32])| {
            let mut out = vec![0f32; batch * n_out];
            for b in 0..batch {
                f(
                    &bytes,
                    n_out,
                    n_in,
                    &x[b * n_in..(b + 1) * n_in],
                    &mut out[b * n_out..(b + 1) * n_out],
                );
            }
            out
        };

        let mut got = vec![0f32; batch * n_out];
        matmul_q6_k_exact_batched(&bytes, n_out, n_in, &x, &mut got, batch);
        for (i, (&g, &e)) in got.iter().zip(&single(matmul_q6_k_exact)).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-3, "exact elem {i}: {g} vs {e}");
        }

        let mut got = vec![0f32; batch * n_out];
        matmul_q6_k_q8act_batched(&bytes, n_out, n_in, &x, &mut got, batch);
        for (i, (&g, &e)) in got.iter().zip(&single(matmul_q6_k_q8act)).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-5, "int8 elem {i}: {g} vs {e}");
        }
    }

    #[test]
    fn matmul_q8_0_parallel_threshold_path_matches_too() {
        // Force the parallel path with n_out > threshold.
        let n_out = 512;
        let n_in = 64;
        let bytes = build_q8_0_row_bytes(n_out, n_in / 32);
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32 * 0.01).cos()).collect();
        let mut got = vec![0f32; n_out];
        matmul_q8_0_exact(&bytes, n_out, n_in, &x, &mut got);
        let expect = reference_matmul(&bytes, n_out, n_in, &x);
        for (i, (&g, &e)) in got.iter().zip(&expect).enumerate() {
            let denom = e.abs().max(g.abs()).max(1.0);
            assert!((g - e).abs() / denom < 1e-4, "row {i}: {g} vs {e}");
        }
    }

    // touch passthrough so the import doesn't go unused on a stripped build.
    #[allow(dead_code)]
    fn _passthrough_ref() {
        let mut x = [0.0; 1];
        passthrough::dequantize_f32(&[0, 0, 0, 0], &mut x);
    }

    /// Random weight rows of an int8 kind with finite, ordinary scales.
    fn int8_rows(kind: Int8Kind, n_out: usize, n_in: usize, seed: usize) -> Vec<u8> {
        let bytes_per_row = kind.bytes_per_row(n_in);
        let mut v: Vec<u8> = (0..n_out * bytes_per_row)
            .map(|i| ((i + seed * 7919).wrapping_mul(2654435761) >> 13) as u8)
            .collect();
        let (block, at): (usize, &[(usize, [u8; 2])]) = match kind {
            Int8Kind::Q8_0 => (34, &[(0, [0x00, 0x24])]),
            Int8Kind::Q4_K => (144, &[(0, [0x00, 0x2c]), (2, [0x00, 0x28])]),
            Int8Kind::Q6_K => (210, &[(208, [0x00, 0x2c])]),
        };
        for blk in v.chunks_exact_mut(block) {
            for &(off, b) in at {
                blk[off..off + 2].copy_from_slice(&b);
            }
        }
        v
    }

    /// The batched int8 driver as it was before the panel pack went
    /// parallel and the transpose moved into the GEMM tasks: serial
    /// pack, `[n_out][batch]` temporary, row-major transpose.
    fn old_q8act_batched(
        kind: Int8Kind,
        bytes: &[u8],
        n_out: usize,
        n_in: usize,
        x: &[f32],
        batch: usize,
    ) -> Vec<f32> {
        use rayon::prelude::*;
        let gemm = kind.kernels().1;
        let bytes_per_row = bytes.len() / n_out;
        let mut tmp = vec![0.0_f32; n_out * batch];
        let chunk = row_chunk(bytes_per_row);
        let panel = Q8ActPanel::pack(x, n_in, batch);
        tmp.par_chunks_mut(chunk * batch)
            .zip(bytes.par_chunks(chunk * bytes_per_row))
            .for_each(|(outs, rows)| {
                gemm(rows, rows.len() / bytes_per_row, &panel, outs);
            });
        let mut out = vec![0f32; n_out * batch];
        for i in 0..n_out {
            for b in 0..batch {
                out[b * n_out + i] = tmp[i * batch + b];
            }
        }
        out
    }

    /// The parallel panel pack builds the serial pack's panel exactly.
    #[test]
    fn parallel_panel_pack_matches_serial_pack() {
        for &(n_in, n_act) in &[
            (256usize, 1usize),
            (512, 3),
            (3072, 7),
            (4096, 32),
            (8192, 5),
        ] {
            let x: Vec<f32> = (0..n_in * n_act)
                .map(|i| ((i as f32) * 0.013).sin() * 3.0)
                .collect();
            let (a, b) = (
                Q8ActPanel::pack(&x, n_in, n_act),
                pack_panel(&x, n_in, n_act),
            );
            assert_eq!(
                (a.n_act, a.n_slots, a.blocks),
                (b.n_act, b.n_slots, b.blocks)
            );
            assert_eq!(a.q, b.q, "{n_in} x {n_act}: q");
            assert_eq!(a.q_pairs, b.q_pairs, "{n_in} x {n_act}: q_pairs");
            assert_eq!(a.sum, b.sum, "{n_in} x {n_act}: sum");
            let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&a.d), bits(&b.d), "{n_in} x {n_act}: d");
        }
    }

    /// The batched int8 drivers (stripes written from the GEMM tasks)
    /// against the old serial-pack-then-transpose driver, bit for bit.
    #[test]
    fn batched_int8_driver_matches_the_old_transpose() {
        if !(use_int8() && use_int8_gemm()) {
            eprintln!("no int8 GEMM tile on this CPU; nothing to compare");
            return;
        }
        for kind in [Int8Kind::Q8_0, Int8Kind::Q4_K, Int8Kind::Q6_K] {
            for &(n_out, n_in) in &[(300usize, 512usize), (1024, 1024), (257, 256)] {
                let bytes = int8_rows(kind, n_out, n_in, n_out);
                for &batch in &[2usize, 3, 4, 7, 32] {
                    let x: Vec<f32> = (0..batch * n_in)
                        .map(|i| ((i as f32) * 0.0071).sin() * 2.0)
                        .collect();
                    let want = old_q8act_batched(kind, &bytes, n_out, n_in, &x, batch);
                    let mut got = vec![0f32; batch * n_out];
                    kind.matmul_batched(&bytes, n_out, n_in, &x, &mut got, batch);
                    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
                        assert_eq!(
                            g.to_bits(),
                            w.to_bits(),
                            "{kind:?} {n_out}x{n_in} batch {batch} [{i}]"
                        );
                    }
                }
            }
        }
    }

    /// The fused drivers against one per-weight call per target, bit for
    /// bit: a mixed (Q4_K, Q4_K, Q6_K) Q/K/V triple and a (Q8_0, Q8_0)
    /// gate/up pair, single and batched.
    #[test]
    fn fused_int8_matmuls_match_per_weight_calls() {
        let triple = [
            (Int8Kind::Q4_K, 512usize),
            (Int8Kind::Q4_K, 128),
            (Int8Kind::Q6_K, 128),
        ];
        let pair = [(Int8Kind::Q8_0, 768usize), (Int8Kind::Q8_0, 768)];
        for (shapes, n_in) in [(&triple[..], 512usize), (&pair[..], 256)] {
            let weights: Vec<Vec<u8>> = shapes
                .iter()
                .enumerate()
                .map(|(i, &(k, n_out))| int8_rows(k, n_out, n_in, i + 1))
                .collect();
            for &batch in &[1usize, 3, 4, 7, 32] {
                let x: Vec<f32> = (0..batch * n_in)
                    .map(|i| ((i as f32) * 0.0093 + 0.2).cos() * 1.5)
                    .collect();
                let want: Vec<Vec<f32>> = shapes
                    .iter()
                    .zip(&weights)
                    .map(|(&(k, n_out), w)| {
                        let mut o = vec![0f32; batch * n_out];
                        if batch == 1 {
                            k.matmul(w, n_out, n_in, &x, &mut o);
                        } else {
                            k.matmul_batched(w, n_out, n_in, &x, &mut o, batch);
                        }
                        o
                    })
                    .collect();
                let mut outs: Vec<Vec<f32>> = shapes
                    .iter()
                    .map(|&(_, n_out)| vec![f32::NAN; batch * n_out])
                    .collect();
                let mut targets: Vec<Q8Target<'_>> = shapes
                    .iter()
                    .zip(&weights)
                    .zip(outs.iter_mut())
                    .map(|((&(kind, n_out), bytes), out)| Q8Target {
                        kind,
                        bytes,
                        n_out,
                        out,
                    })
                    .collect();
                if batch == 1 {
                    matmul_q8act_many(&x, n_in, &mut targets);
                } else {
                    matmul_q8act_many_batched(&x, n_in, batch, &mut targets);
                }
                for (t, (g, w)) in outs.iter().zip(&want).enumerate() {
                    for (i, (a, b)) in g.iter().zip(w).enumerate() {
                        assert_eq!(a.to_bits(), b.to_bits(), "target {t} batch {batch} [{i}]");
                    }
                }
            }
        }
    }
}
