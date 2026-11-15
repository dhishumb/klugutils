//! Ops for the Llama-family forward pass.
//!
//! All functions take primitive `&[f32]` / `&mut [f32]` slices and explicit
//! shape parameters. None of them allocate. Bounds are checked with
//! `assert_eq!` — they're compile-time wrong, not user-input wrong, so a
//! panic is the right failure mode.

// Index loops are deliberate in kernel code so they match the scalar
// references and the block layouts line for line.
#![allow(clippy::needless_range_loop)]

/// Matrix-vector multiply: `out = weight @ x`.
///
/// - `weight` is row-major with shape `[n_out, n_in]`; element `(i, j)` lives
///   at `weight[i * n_in + j]`.
/// - `x` has length `n_in`.
/// - `out` has length `n_out`; values are overwritten (not accumulated).
///
/// The per-row inner product goes through the SIMD `dot_f32` kernel in
/// `aalpaca-kernels-portable` (NEON FMA on aarch64, auto-vectorised scalar
/// elsewhere). Above [`MATMUL_PARALLEL_THRESHOLD`] rows we fan out across
/// cores with rayon — small matmuls (Q/K/V projections that touch the
/// residual stream) skip rayon to avoid its per-call overhead.
pub fn matmul_f32(weight: &[f32], n_out: usize, n_in: usize, x: &[f32], out: &mut [f32]) {
    assert_eq!(
        weight.len(),
        n_out * n_in,
        "weight: expected {n_out}*{n_in} = {} elements, got {}",
        n_out * n_in,
        weight.len()
    );
    assert_eq!(
        x.len(),
        n_in,
        "x: expected {n_in} elements, got {}",
        x.len()
    );
    assert_eq!(
        out.len(),
        n_out,
        "out: expected {n_out} elements, got {}",
        out.len()
    );

    use aalpaca_kernels_portable::matmul::dot_f32;

    if n_out < MATMUL_PARALLEL_THRESHOLD {
        for i in 0..n_out {
            let row = &weight[i * n_in..(i + 1) * n_in];
            out[i] = dot_f32(row, x);
        }
    } else {
        use rayon::prelude::*;
        out.par_iter_mut().enumerate().for_each(|(i, dst)| {
            let row = &weight[i * n_in..(i + 1) * n_in];
            *dst = dot_f32(row, x);
        });
    }
}

/// Below this many output rows, run sequentially. Rayon's per-call overhead
/// (~10–50 µs) outweighs the work in small matmuls (Q/K/V projections with
/// `n_out ≤ 2048` for Llama-3B). Tuned empirically against the bring-up
/// model — re-evaluate if Llama-7B+ becomes a target.
pub const MATMUL_PARALLEL_THRESHOLD: usize = 256;

/// Batched matmul: `out[b, :] = weight @ x[b, :]` for `b in 0..batch_size`.
///
/// `x` is `[batch_size, n_in]` row-major; `out` is `[batch_size, n_out]`
/// row-major. Used by the continuous-batching scheduler to amortize
/// concurrent-session matmuls — N sessions sharing the same weight row
/// reload across B different x vectors.
///
/// This commit ships a correct-but-unoptimized implementation that
/// parallelizes across batch elements via rayon. The expected perf win
/// from batching (sharing weight loads in L1 across B inputs) requires
/// NEON-batched dot kernels that broadcast a weight lane against B
/// accumulators — those land in a follow-up commit. The API surface
/// here matters: the scheduler can be wired against it immediately.
pub fn matmul_f32_batched(
    weight: &[f32],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch_size: usize,
) {
    assert_eq!(
        weight.len(),
        n_out * n_in,
        "weight: expected {n_out}*{n_in} = {} elements, got {}",
        n_out * n_in,
        weight.len()
    );
    assert_eq!(
        x.len(),
        batch_size * n_in,
        "x: expected {batch_size}*{n_in} = {} elements, got {}",
        batch_size * n_in,
        x.len()
    );
    assert_eq!(
        out.len(),
        batch_size * n_out,
        "out: expected {batch_size}*{n_out} = {} elements, got {}",
        batch_size * n_out,
        out.len()
    );

    if batch_size == 0 {
        return;
    }
    if batch_size == 1 {
        return matmul_f32(weight, n_out, n_in, x, out);
    }

    use aalpaca_kernels_portable::matmul::dot_f32;
    use rayon::prelude::*;

    out.par_chunks_exact_mut(n_out)
        .zip(x.par_chunks_exact(n_in))
        .for_each(|(out_b, x_b)| {
            for i in 0..n_out {
                let row = &weight[i * n_in..(i + 1) * n_in];
                out_b[i] = dot_f32(row, x_b);
            }
        });
}

/// RMSNorm: `out = (x / sqrt(mean(x^2) + eps)) * weight`.
///
/// All three slices have the same length. `weight` is the per-dim learnable
/// scale loaded from the model.
pub fn rmsnorm(x: &[f32], weight: &[f32], eps: f32, out: &mut [f32]) {
    let n = x.len();
    assert_eq!(weight.len(), n);
    assert_eq!(out.len(), n);
    let mut sum_sq = 0.0f32;
    for &v in x {
        sum_sq += v * v;
    }
    let inv = (sum_sq / n as f32 + eps).sqrt().recip();
    for i in 0..n {
        out[i] = x[i] * inv * weight[i];
    }
}

/// In-place numerically-stable softmax over a single row.
///
/// Delegates to the NEON-accelerated kernel in `aalpaca-kernels-portable` on
/// aarch64; the kernel falls back to a scalar reference everywhere else.
pub fn softmax_inplace(x: &mut [f32]) {
    aalpaca_kernels_portable::softmax::softmax_inplace(x);
}

/// In-place RoPE — interleaved pair layout (used by Llama 1/2/3, Qwen 2.5,
/// Mistral 7B). For each head, pairs `(2k, 2k+1)` for `k in 0..head_dim/2`
/// are rotated by `position * theta_base^(-2k / head_dim)`.
///
/// `x` has shape `[n_heads, head_dim]`. `head_dim` must be even.
pub fn rope_inplace(
    x: &mut [f32],
    n_heads: usize,
    head_dim: usize,
    position: usize,
    theta_base: f32,
) {
    assert_eq!(
        x.len(),
        n_heads * head_dim,
        "x: expected {n_heads}*{head_dim} = {} elements, got {}",
        n_heads * head_dim,
        x.len()
    );
    assert_eq!(head_dim % 2, 0, "head_dim must be even, got {head_dim}");
    let half = head_dim / 2;
    let pos = position as f32;
    for h in 0..n_heads {
        let base = h * head_dim;
        for k in 0..half {
            let freq = theta_base.powf(-2.0 * k as f32 / head_dim as f32);
            let angle = pos * freq;
            let (s, c) = angle.sin_cos();
            let i0 = base + 2 * k;
            let i1 = i0 + 1;
            let a = x[i0];
            let b = x[i1];
            x[i0] = a * c - b * s;
            x[i1] = a * s + b * c;
        }
    }
}

/// `x += y`, elementwise.
/// NeoX-style RoPE: pair element `k` with `k + head_dim/2` within each
/// head (GPT-NeoX, Qwen 2/3, nomic-bert), instead of the adjacent-pair
/// interleaving [`rope_inplace`] applies for Llama.
pub fn rope_neox_inplace(
    x: &mut [f32],
    n_heads: usize,
    head_dim: usize,
    position: usize,
    theta_base: f32,
) {
    assert_eq!(x.len(), n_heads * head_dim);
    assert_eq!(head_dim % 2, 0, "head_dim must be even, got {head_dim}");
    let half = head_dim / 2;
    let pos = position as f32;
    for h in 0..n_heads {
        let base = h * head_dim;
        for k in 0..half {
            let freq = theta_base.powf(-2.0 * k as f32 / head_dim as f32);
            let angle = pos * freq;
            let (s, c) = angle.sin_cos();
            let a = x[base + k];
            let b = x[base + k + half];
            x[base + k] = a * c - b * s;
            x[base + k + half] = a * s + b * c;
        }
    }
}

pub fn add_inplace(x: &mut [f32], y: &[f32]) {
    assert_eq!(x.len(), y.len());
    for i in 0..x.len() {
        x[i] += y[i];
    }
}

/// `x *= y`, elementwise.
pub fn mul_inplace(x: &mut [f32], y: &[f32]) {
    assert_eq!(x.len(), y.len());
    for i in 0..x.len() {
        x[i] *= y[i];
    }
}

/// SiLU activation in place: `x = x * sigmoid(x)`. Used in the SwiGLU MLP.
pub fn silu_inplace(x: &mut [f32]) {
    for v in x.iter_mut() {
        *v = *v / (1.0 + (-*v).exp());
    }
}

/// GELU activation (tanh approximation) in place. Used in Gemma 2's GeGLU MLP.
///
/// `gelu(x) ≈ 0.5 * x * (1 + tanh(sqrt(2/π) * (x + 0.044715 * x^3)))`
pub fn gelu_tanh_inplace(x: &mut [f32]) {
    const COEF: f32 = 0.797_884_6; // sqrt(2/π)
    const KAPPA: f32 = 0.044_715;
    for v in x.iter_mut() {
        let xv = *v;
        let inner = COEF * (xv + KAPPA * xv * xv * xv);
        *v = 0.5 * xv * (1.0 + inner.tanh());
    }
}

/// "Quick" GELU in place: `x * sigmoid(1.702 x)`, written as ggml's
/// `gelu_quick` writes it, `x * (1 / (1 + exp(-1.702 x)))`. The Gemma 4
/// vision tower's gated MLP uses it.
pub fn gelu_quick_inplace(x: &mut [f32]) {
    const COEF: f32 = -1.702;
    for v in x.iter_mut() {
        let xv = *v;
        *v = xv * (1.0 / (1.0 + (COEF * xv).exp()));
    }
}

/// Soft-cap a slice in place: `x = cap * tanh(x / cap)`. Used by Gemma 2 on
/// attention scores (cap = 50) and final logits (cap = 30).
pub fn softcap_inplace(x: &mut [f32], cap: f32) {
    debug_assert!(cap > 0.0);
    let inv = 1.0 / cap;
    for v in x.iter_mut() {
        *v = cap * (*v * inv).tanh();
    }
}

/// Scale a slice in place by a constant.
pub fn scale_inplace(x: &mut [f32], factor: f32) {
    for v in x.iter_mut() {
        *v *= factor;
    }
}

/// Convert a slice of `half::f16` to F32. Loader helper.
pub fn copy_f16_to_f32(src: &[half::f16], dst: &mut [f32]) {
    assert_eq!(src.len(), dst.len());
    for i in 0..src.len() {
        dst[i] = src[i].to_f32();
    }
}

/// Convert a raw F16 byte slice (little-endian, two bytes per element) to F32.
/// Used when reading F16 weights directly from a GGUF mmap.
pub fn copy_f16_bytes_to_f32(src: &[u8], dst: &mut [f32]) {
    assert_eq!(
        src.len(),
        dst.len() * 2,
        "src bytes must be exactly 2 * dst elements"
    );
    for i in 0..dst.len() {
        let bits = u16::from_le_bytes([src[i * 2], src[i * 2 + 1]]);
        dst[i] = half::f16::from_bits(bits).to_f32();
    }
}

/// Activation rows per tile in [`matmul_f32_tiled`].
pub const TILE_ROWS: usize = 32;
/// Weight rows (outputs) per tile in [`matmul_f32_tiled`]; also the unit
/// of parallel work.
pub const TILE_COLS: usize = 64;

/// Cache-tiled batched matmul for wide batches (an encoder's 1,500
/// frames): `out[b, :] = weight @ x[b, :]`, shapes as
/// [`matmul_f32_batched`].
///
/// [`matmul_f32_batched`] streams the whole weight once per batch row,
/// which is right for a handful of decode sessions and ruinous for a
/// thousand rows. Here each task owns [`TILE_COLS`] weight rows and walks
/// the batch [`TILE_ROWS`] rows at a time, so a weight row is read from
/// memory once per tile and reused from L1 across the tile's rows. The
/// inner product is the same NEON `dot_f32`, so results equal
/// [`matmul_f32_batched`]'s bit for bit; only the order of the work
/// changes. Tasks fan out over output blocks with rayon.
pub fn matmul_f32_tiled(
    weight: &[f32],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    tiled(weight, n_out, n_in, x, out, batch, true)
}

/// [`matmul_f32_tiled`] on the calling thread only, for callers that
/// already parallelise above it (one attention head per task).
pub fn matmul_f32_tiled_seq(
    weight: &[f32],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    tiled(weight, n_out, n_in, x, out, batch, false)
}

fn tiled(
    weight: &[f32],
    n_out: usize,
    n_in: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
    parallel: bool,
) {
    assert_eq!(weight.len(), n_out * n_in, "weight shape");
    assert_eq!(x.len(), batch * n_in, "x shape");
    assert_eq!(out.len(), batch * n_out, "out shape");
    if batch == 0 || n_out == 0 {
        return;
    }
    use aalpaca_kernels_portable::matmul::dot_f32;
    // Output transposed ([n_out, batch]) so each task owns a contiguous
    // block of whole output columns; transposed back at the end.
    let mut out_t = vec![0.0f32; n_out * batch];
    let block = |blk: usize, ot: &mut [f32]| {
        let c0 = blk * TILE_COLS;
        let ncols = ot.len() / batch;
        for r0 in (0..batch).step_by(TILE_ROWS) {
            let r1 = (r0 + TILE_ROWS).min(batch);
            for c in 0..ncols {
                let w = &weight[(c0 + c) * n_in..(c0 + c + 1) * n_in];
                for r in r0..r1 {
                    ot[c * batch + r] = dot_f32(w, &x[r * n_in..(r + 1) * n_in]);
                }
            }
        }
    };
    if parallel {
        use rayon::prelude::*;
        out_t
            .par_chunks_mut(TILE_COLS * batch)
            .enumerate()
            .for_each(|(blk, ot)| block(blk, ot));
    } else {
        for (blk, ot) in out_t.chunks_mut(TILE_COLS * batch).enumerate() {
            block(blk, ot);
        }
    }
    for c in 0..n_out {
        for r in 0..batch {
            out[r * n_out + c] = out_t[c * batch + r];
        }
    }
}

/// LayerNorm with bias over rows of `n`, in place:
/// `y = (x - mean) / sqrt(var + eps) * w + b`.
///
/// The mean and the variance accumulate in f64 and the centred values
/// are scaled in f32, as ggml's `ggml_norm` does (whisper.cpp's encoder
/// and decoder norms), so long rows do not lose precision to the sum.
pub fn layer_norm_rows(x: &mut [f32], n: usize, w: &[f32], b: &[f32], eps: f32) {
    assert_eq!(w.len(), n);
    assert_eq!(b.len(), n);
    assert_eq!(x.len() % n, 0);
    for row in x.chunks_mut(n) {
        let sum: f64 = row.iter().map(|&v| f64::from(v)).sum();
        let mean = (sum / n as f64) as f32;
        let mut sum2 = 0.0f64;
        for v in row.iter_mut() {
            *v -= mean;
            sum2 += f64::from(*v * *v);
        }
        let var = (sum2 / n as f64) as f32;
        let scale = 1.0 / (var + eps).sqrt();
        for (i, v) in row.iter_mut().enumerate() {
            *v = *v * scale * w[i] + b[i];
        }
    }
}

/// Periodic Hann window of length `n`, `0.5 (1 - cos(2 pi i / n))`, as
/// `torch.hann_window(n)` (Whisper's STFT window) and whisper.cpp build it.
pub fn hann_periodic(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = (2.0 * std::f64::consts::PI * i as f64 / n as f64) as f32;
            (0.5 * (1.0 - f64::from(t.cos()))) as f32
        })
        .collect()
}

/// The real DFT of an `n`-sample frame as a matrix, so a batch of frames
/// transforms with one GEMM: a weight of `2 * (n / 2 + 1)` rows by `n`,
/// row `2k` holding `cos(2 pi k j / n)` and row `2k + 1` holding
/// `-sin(2 pi k j / n)`. `out = W @ frame` is then the bins `0..=n/2`
/// interleaved as (re, im). The angle is reduced to `k j mod n` before
/// it is evaluated in f64, so every entry is the exact twiddle rounded
/// once to f32.
pub fn dft_twiddle(n: usize) -> Vec<f32> {
    let bins = n / 2 + 1;
    let mut w = vec![0.0f32; 2 * bins * n];
    for k in 0..bins {
        for j in 0..n {
            let a = 2.0 * std::f64::consts::PI * ((k * j) % n) as f64 / n as f64;
            w[(2 * k) * n + j] = a.cos() as f32;
            w[(2 * k + 1) * n + j] = (-a.sin()) as f32;
        }
    }
    w
}

/// Slaney-style mel filterbank, `[n_mels, n_fft / 2 + 1]` row-major, as
/// `librosa.filters.mel(sr, n_fft, n_mels)` computes it with its defaults
/// (`htk = False`, `norm = "slaney"`, `fmin = 0`, `fmax = sr / 2`): the
/// filters Whisper's `mel_filters.npz` holds and whisper.cpp's model file
/// carries. Arithmetic is f64 with librosa's two roundings to f32 (the
/// triangle, then the area normalisation), so the table matches the
/// reference to f32 precision.
pub fn mel_filterbank_slaney(sample_rate: u32, n_fft: usize, n_mels: usize) -> Vec<f32> {
    // Slaney's mel scale: linear below 1 kHz, logarithmic above.
    const F_SP: f64 = 200.0 / 3.0;
    const MIN_LOG_HZ: f64 = 1000.0;
    const MIN_LOG_MEL: f64 = MIN_LOG_HZ / F_SP;
    let logstep = 6.4f64.ln() / 27.0;
    let hz_to_mel = |f: f64| {
        if f >= MIN_LOG_HZ {
            MIN_LOG_MEL + (f / MIN_LOG_HZ).ln() / logstep
        } else {
            f / F_SP
        }
    };
    let mel_to_hz = |m: f64| {
        if m >= MIN_LOG_MEL {
            MIN_LOG_HZ * (logstep * (m - MIN_LOG_MEL)).exp()
        } else {
            F_SP * m
        }
    };
    let bins = n_fft / 2 + 1;
    let sr = f64::from(sample_rate);
    // np.fft.rfftfreq(n_fft, 1 / sr)
    let val = 1.0 / (n_fft as f64 * (1.0 / sr));
    let fft_freqs: Vec<f64> = (0..bins).map(|i| i as f64 * val).collect();
    // np.linspace(min_mel, max_mel, n_mels + 2), then back to Hz.
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(sr / 2.0));
    let n_pts = n_mels + 2;
    let step = (hi - lo) / (n_pts - 1) as f64;
    let mel_f: Vec<f64> = (0..n_pts)
        .map(|i| {
            if i == n_pts - 1 {
                mel_to_hz(hi)
            } else {
                mel_to_hz(i as f64 * step + lo)
            }
        })
        .collect();
    let mut w = vec![0.0f32; n_mels * bins];
    for m in 0..n_mels {
        let fdiff_lo = mel_f[m + 1] - mel_f[m];
        let fdiff_hi = mel_f[m + 2] - mel_f[m + 1];
        let enorm = 2.0 / (mel_f[m + 2] - mel_f[m]);
        for (k, &f) in fft_freqs.iter().enumerate() {
            let lower = -(mel_f[m] - f) / fdiff_lo;
            let upper = (mel_f[m + 2] - f) / fdiff_hi;
            let tri = lower.min(upper).max(0.0) as f32;
            w[m * bins + k] = (f64::from(tri) * enorm) as f32;
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() < tol
    }

    #[test]
    fn matmul_2x2_times_vec() {
        // W = [[1, 2], [3, 4]]; x = [5, 6]
        // out[0] = 1*5 + 2*6 = 17
        // out[1] = 3*5 + 4*6 = 39
        let w = [1.0, 2.0, 3.0, 4.0];
        let x = [5.0, 6.0];
        let mut out = [0.0; 2];
        matmul_f32(&w, 2, 2, &x, &mut out);
        assert_eq!(out, [17.0, 39.0]);
    }

    #[test]
    fn matmul_handles_non_square() {
        // W is 3 rows, 2 cols
        let w = [1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let x = [2.0, 3.0];
        let mut out = [0.0; 3];
        matmul_f32(&w, 3, 2, &x, &mut out);
        // row 0: 1*2 + 0*3 = 2
        // row 1: 0*2 + 1*3 = 3
        // row 2: 1*2 + 1*3 = 5
        assert_eq!(out, [2.0, 3.0, 5.0]);
    }

    #[test]
    fn rmsnorm_known_values() {
        // x = [1, 2, 3, 4]; eps=0; weight=ones
        // mean(x^2) = 30/4 = 7.5
        // inv = 1/sqrt(7.5) ≈ 0.3651483716
        let x = [1.0, 2.0, 3.0, 4.0];
        let w = [1.0; 4];
        let mut out = [0.0; 4];
        rmsnorm(&x, &w, 0.0, &mut out);
        let inv = (7.5_f32).sqrt().recip();
        for i in 0..4 {
            assert!(
                approx(out[i], (i as f32 + 1.0) * inv, 1e-6),
                "out[{i}] = {} (want {})",
                out[i],
                (i as f32 + 1.0) * inv
            );
        }
    }

    #[test]
    fn rmsnorm_uses_weight() {
        let x = [1.0, 1.0, 1.0, 1.0];
        let w = [2.0, 4.0, 8.0, 16.0];
        let mut out = [0.0; 4];
        // mean(x^2) = 1; inv = 1; so out = weight
        rmsnorm(&x, &w, 0.0, &mut out);
        assert_eq!(out, w);
    }

    #[test]
    fn softmax_sums_to_one() {
        let mut x = [1.0, 2.0, 3.0];
        softmax_inplace(&mut x);
        let sum: f32 = x.iter().sum();
        assert!(approx(sum, 1.0, 1e-6), "sum = {sum}");
        // monotone preserves order
        assert!(x[0] < x[1] && x[1] < x[2]);
    }

    #[test]
    fn softmax_stable_under_offset() {
        // softmax is shift-invariant: softmax(x) == softmax(x + c).
        let mut a = [1.0, 2.0, 3.0];
        let mut b = [1001.0, 1002.0, 1003.0];
        softmax_inplace(&mut a);
        softmax_inplace(&mut b);
        for i in 0..3 {
            assert!(approx(a[i], b[i], 1e-6));
        }
    }

    #[test]
    fn rope_position_zero_is_identity() {
        let mut x = [1.0, 0.5, -0.5, 2.0]; // n_heads=1, head_dim=4
        let original = x;
        rope_inplace(&mut x, 1, 4, 0, 10000.0);
        for i in 0..4 {
            assert!(approx(x[i], original[i], 1e-6));
        }
    }

    #[test]
    fn rope_position_one_head_dim_two() {
        // head_dim=2, so half=1, k=0, freq = theta^(-2*0/2) = 1.
        // angle = pos * freq = 1; (s, c) = (sin 1, cos 1).
        // x = [1, 0] → [cos(1), sin(1)].
        let mut x = [1.0, 0.0];
        rope_inplace(&mut x, 1, 2, 1, 10000.0);
        let (s, c) = (1.0_f32).sin_cos();
        assert!(approx(x[0], c, 1e-6), "x[0] = {} (want cos 1 = {c})", x[0]);
        assert!(approx(x[1], s, 1e-6), "x[1] = {} (want sin 1 = {s})", x[1]);
    }

    #[test]
    fn rope_multi_head_processes_each_independently() {
        // Two heads of dim 2. Both start as [1, 0]; result should be identical
        // per head at the same position.
        let mut x = [1.0, 0.0, 1.0, 0.0];
        rope_inplace(&mut x, 2, 2, 3, 10000.0);
        assert!(approx(x[0], x[2], 1e-6));
        assert!(approx(x[1], x[3], 1e-6));
    }

    #[test]
    fn add_and_mul_inplace() {
        let mut x = [1.0, 2.0, 3.0];
        let y = [0.5, 0.5, 0.5];
        add_inplace(&mut x, &y);
        assert_eq!(x, [1.5, 2.5, 3.5]);
        mul_inplace(&mut x, &y);
        assert_eq!(x, [0.75, 1.25, 1.75]);
    }

    #[test]
    fn silu_known_values() {
        // silu(0) = 0
        // silu(1) = 1 / (1 + e^-1) ≈ 0.7310585786
        // silu(-1) = -1 / (1 + e^1) ≈ -0.2689414213
        let mut x = [0.0, 1.0, -1.0];
        silu_inplace(&mut x);
        assert!(approx(x[0], 0.0, 1e-7));
        assert!(approx(x[1], 0.731_058_6, 1e-6));
        assert!(approx(x[2], -0.268_941_43, 1e-6));
    }

    #[test]
    fn f16_bytes_round_trip() {
        // half-precision representation of 1.0 is bits 0x3C00.
        let src = [0x00u8, 0x3C, 0x00, 0xBC]; // 1.0, then -1.0
        let mut dst = [0.0_f32; 2];
        copy_f16_bytes_to_f32(&src, &mut dst);
        assert_eq!(dst, [1.0, -1.0]);
    }

    #[test]
    fn matmul_f32_batched_matches_sequential_for_size_one() {
        // B=1: must exactly equal the unbatched call.
        let n_out = 8;
        let n_in = 16;
        let weight: Vec<f32> = (0..n_out * n_in).map(|i| (i as f32) * 0.01).collect();
        let x: Vec<f32> = (0..n_in).map(|i| (i as f32) * 0.1 - 0.5).collect();

        let mut seq_out = vec![0.0; n_out];
        matmul_f32(&weight, n_out, n_in, &x, &mut seq_out);

        let mut batch_out = vec![0.0; n_out];
        matmul_f32_batched(&weight, n_out, n_in, &x, &mut batch_out, 1);

        assert_eq!(seq_out, batch_out);
    }

    #[test]
    fn matmul_f32_batched_matches_sequential_for_multi_batch() {
        // B>1: each row of `out` must equal an unbatched call on that
        // row of `x`.
        let n_out = 12;
        let n_in = 20;
        let batch = 4;
        let weight: Vec<f32> = (0..n_out * n_in).map(|i| (i as f32) * 0.013).collect();

        let mut x = vec![0.0_f32; batch * n_in];
        for b in 0..batch {
            for j in 0..n_in {
                x[b * n_in + j] = (b as f32) * 0.5 + (j as f32) * 0.07;
            }
        }

        let mut batch_out = vec![0.0; batch * n_out];
        matmul_f32_batched(&weight, n_out, n_in, &x, &mut batch_out, batch);

        for b in 0..batch {
            let x_b = &x[b * n_in..(b + 1) * n_in];
            let mut expect = vec![0.0; n_out];
            matmul_f32(&weight, n_out, n_in, x_b, &mut expect);
            for i in 0..n_out {
                let got = batch_out[b * n_out + i];
                let denom = expect[i].abs().max(got.abs()).max(1.0);
                assert!(
                    (got - expect[i]).abs() / denom < 1e-4,
                    "batch={b} row={i}: got {got} vs {}",
                    expect[i]
                );
            }
        }
    }

    #[test]
    fn matmul_f32_batched_empty_batch_is_noop() {
        // batch_size = 0 must not panic and must not touch out.
        let weight = vec![1.0_f32; 4];
        let x: Vec<f32> = Vec::new();
        let mut out: Vec<f32> = Vec::new();
        matmul_f32_batched(&weight, 2, 2, &x, &mut out, 0);
    }

    #[test]
    fn matmul_f32_batched_exercises_parallel_path() {
        // n_out > MATMUL_PARALLEL_THRESHOLD ensures the inner B=1
        // path hits the rayon-parallel branch.
        let n_out = 512;
        let n_in = 8;
        let batch = 3;
        let weight: Vec<f32> = (0..n_out * n_in).map(|i| (i as f32) * 0.001).collect();
        let x: Vec<f32> = (0..batch * n_in).map(|i| (i as f32 * 0.01).sin()).collect();

        let mut batch_out = vec![0.0; batch * n_out];
        matmul_f32_batched(&weight, n_out, n_in, &x, &mut batch_out, batch);

        // Spot-check three (b, i) pairs against a hand-computed dot.
        for &(b, i) in &[(0usize, 0usize), (1, 100), (2, 511)] {
            let row = &weight[i * n_in..(i + 1) * n_in];
            let x_b = &x[b * n_in..(b + 1) * n_in];
            let expect: f32 = row.iter().zip(x_b).map(|(w, v)| w * v).sum();
            let got = batch_out[b * n_out + i];
            let denom = expect.abs().max(got.abs()).max(1.0);
            assert!((got - expect).abs() / denom < 1e-4);
        }
    }

    #[test]
    fn f16_slice_copy() {
        let src = [half::f16::from_f32(1.5), half::f16::from_f32(-2.25)];
        let mut dst = [0.0_f32; 2];
        copy_f16_to_f32(&src, &mut dst);
        assert!(approx(dst[0], 1.5, 1e-3));
        assert!(approx(dst[1], -2.25, 1e-3));
    }

    #[test]
    fn gelu_tanh_known_points() {
        // GELU(0) ≈ 0, GELU(1) ≈ 0.8413, GELU(-1) ≈ -0.1587.
        let mut x = [0.0_f32, 1.0, -1.0];
        gelu_tanh_inplace(&mut x);
        assert!(approx(x[0], 0.0, 1e-4));
        assert!(approx(x[1], 0.8413, 5e-3));
        assert!(approx(x[2], -0.1587, 5e-3));
    }

    #[test]
    fn softcap_saturates_at_cap() {
        let mut x = [0.0_f32, 50.0, 1000.0, -1000.0];
        softcap_inplace(&mut x, 30.0);
        // tanh(0) = 0, so cap * tanh(0/cap) = 0.
        assert!(approx(x[0], 0.0, 1e-6));
        // tanh(1000/30) saturates to 1, so output → 30.
        assert!(approx(x[2], 30.0, 1e-5));
        assert!(approx(x[3], -30.0, 1e-5));
        // 50/30 ≈ 1.667 → tanh ≈ 0.9311 → output ≈ 27.93.
        assert!(approx(x[1], 27.93, 1e-2));
    }

    #[test]
    fn softcap_passes_small_values_nearly_unchanged() {
        let mut x = [0.5_f32, -0.5, 1.0];
        softcap_inplace(&mut x, 30.0);
        // For small x, cap * tanh(x/cap) ≈ x.
        assert!(approx(x[0], 0.5, 1e-3));
        assert!(approx(x[1], -0.5, 1e-3));
        assert!(approx(x[2], 1.0, 1e-3));
    }

    #[test]
    fn scale_multiplies_each_element() {
        let mut x = [1.0_f32, 2.0, -3.0];
        scale_inplace(&mut x, 4.0);
        assert_eq!(x, [4.0, 8.0, -12.0]);
    }

    #[test]
    fn tiled_matmul_equals_batched_bit_for_bit() {
        // Shapes straddling the tile edges: batch and n_out not multiples
        // of TILE_ROWS / TILE_COLS, n_in not a multiple of the NEON width.
        for &(n_out, n_in, batch) in &[
            (1, 1, 1),
            (3, 5, 2),
            (65, 33, 31),
            (130, 17, 70),
            (64, 64, 32),
        ] {
            let w: Vec<f32> = (0..n_out * n_in)
                .map(|i| ((i * 7919) % 101) as f32 / 50.0 - 1.0)
                .collect();
            let x: Vec<f32> = (0..batch * n_in)
                .map(|i| ((i * 104_729) % 89) as f32 / 44.0 - 1.0)
                .collect();
            let mut a = vec![0.0; batch * n_out];
            let mut b = vec![0.0; batch * n_out];
            let mut c = vec![0.0; batch * n_out];
            matmul_f32_batched(&w, n_out, n_in, &x, &mut a, batch);
            matmul_f32_tiled(&w, n_out, n_in, &x, &mut b, batch);
            matmul_f32_tiled_seq(&w, n_out, n_in, &x, &mut c, batch);
            assert_eq!(a, b, "tiled vs batched at {n_out}x{n_in}x{batch}");
            assert_eq!(a, c, "tiled_seq vs batched at {n_out}x{n_in}x{batch}");
        }
    }

    #[test]
    fn layer_norm_rows_normalises_then_scales_and_shifts() {
        let mut x = vec![1.0f32, 2.0, 3.0, 4.0, 10.0, 10.0, 10.0, 10.0];
        let w = [1.0, 2.0, 1.0, 1.0];
        let b = [0.0, 0.0, 0.5, 0.0];
        layer_norm_rows(&mut x, 4, &w, &b, 1e-5);
        // Row 1: mean 2.5, var 1.25.
        let inv = 1.0 / (1.25f32 + 1e-5).sqrt();
        let want = [-1.5 * inv, -0.5 * inv * 2.0, 0.5 * inv + 0.5, 1.5 * inv];
        for (g, e) in x[..4].iter().zip(want) {
            assert!(approx(*g, e, 1e-6), "{g} vs {e}");
        }
        // A constant row normalises to the bias.
        assert_eq!(&x[4..], &[0.0, 0.0, 0.5, 0.0]);
    }

    #[test]
    fn dft_twiddle_transforms_like_a_naive_dft() {
        let n = 12;
        let tw = dft_twiddle(n);
        let frame: Vec<f32> = (0..n)
            .map(|i| (i as f32 * 0.7).sin() + 0.1 * i as f32)
            .collect();
        let bins = n / 2 + 1;
        let mut out = vec![0.0; 2 * bins];
        matmul_f32(&tw, 2 * bins, n, &frame, &mut out);
        for k in 0..bins {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (j, &v) in frame.iter().enumerate() {
                let a = 2.0 * std::f64::consts::PI * (k * j) as f64 / n as f64;
                re += f64::from(v) * a.cos();
                im -= f64::from(v) * a.sin();
            }
            assert!((f64::from(out[2 * k]) - re).abs() < 1e-5, "re bin {k}");
            assert!((f64::from(out[2 * k + 1]) - im).abs() < 1e-5, "im bin {k}");
        }
    }

    #[test]
    fn hann_periodic_shape() {
        let h = hann_periodic(400);
        assert_eq!(h[0], 0.0);
        assert!(approx(h[200], 1.0, 1e-7));
        assert!(approx(h[100], 0.5, 1e-6));
        assert!(approx(h[1], h[399], 1e-7));
    }

    #[test]
    fn slaney_filterbank_shape() {
        let f = mel_filterbank_slaney(16_000, 400, 128);
        assert_eq!(f.len(), 128 * 201);
        // Every filter is a non-negative triangle with some support, and
        // the DC bin falls in none of them (the first filter starts at 0 Hz).
        for m in 0..128 {
            let row = &f[m * 201..(m + 1) * 201];
            assert!(row.iter().all(|&v| v >= 0.0));
            assert!(row.iter().any(|&v| v > 0.0), "filter {m} is empty");
        }
        assert_eq!(f[0], 0.0);
    }
}
