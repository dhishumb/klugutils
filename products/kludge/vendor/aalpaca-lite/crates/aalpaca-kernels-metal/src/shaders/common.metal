// Shared declarations for every aalpaca kernel. Concatenated ahead of the
// per-kernel sources at library build time (see `SHADER_SOURCE` in lib.rs),
// so anything here is visible to all of them.
//
// Block layouts mirror `aalpaca-quant` byte for byte; that crate's CPU
// decoders are the oracle every kernel is tested against.

#include <metal_stdlib>
using namespace metal;

// Q8_0: 32 weights per block, 34 bytes: f16 scale `d` then 32 int8 quants.
// y = d * q.
constant constexpr uint Q8_0_BLOCK = 32;
constant constexpr uint Q8_0_BYTES = 34;

// K-quants: 256 weights per block, 8 sub-blocks of 32 (Q4_K / Q5_K) or
// 16 sub-blocks of 16 (Q3_K / Q6_K).
constant constexpr uint QK_K = 256;
constant constexpr uint Q4_K_BYTES = 144;   // d, dmin, scales[12], qs[128]
constant constexpr uint Q5_K_BYTES = 176;   // d, dmin, scales[12], qh[32], qs[128]
constant constexpr uint Q6_K_BYTES = 210;   // ql[128], qh[64], sc[16], d
constant constexpr uint Q3_K_BYTES = 110;   // hmask[32], qs[64], scales[12], d

// Matrix-vector product parameters. `blocks_per_row = n_in / block_size`
// for the kernel's quant kind; it is passed rather than derived so the
// host stays the single source of truth for the layout.
struct GemvParams {
    uint n_out;
    uint n_in;
    uint blocks_per_row;
    // Expert-indexed mode (mixture-of-experts decode): threadgroup row
    // `k` of the grid runs the matvec for expert `sel[k]`, whose weights
    // start `sel[k] * expert_stride` bytes past W, reading x row
    // `k / x_div` (`x_stride` floats apart) and writing y row `k`
    // (`y_stride` apart). expert_stride == 0 means plain single-matrix
    // mode. x_div >= 1 always (the host sets it).
    uint expert_stride;
    uint x_stride;
    uint y_stride;
    uint x_div;
};

// Resolve the expert-indexed offsets for grid row `k`. Plain mode leaves
// the pointers untouched.
#define GEMV_EXPERT_PROLOGUE()                                                                 \
    const uint tg = tg2.x;                                                                     \
    if (p.expert_stride != 0) {                                                                \
        const uint k = tg2.y;                                                                  \
        W += (ulong)sel[k] * p.expert_stride;                                                  \
        x += (ulong)(k / p.x_div) * p.x_stride;                                                \
        y += (ulong)k * p.y_stride;                                                            \
    }

// Matvec tiling. Each simdgroup owns GEMV_ROWS_PER_SG consecutive rows;
// GEMV_SG_PER_TG simdgroups make a threadgroup. The host mirrors these
// in `gemv.rs` when it sizes the dispatch.
constant constexpr uint GEMV_ROWS_PER_SG = 4;
constant constexpr uint GEMV_SG_PER_TG = 4;
constant constexpr uint GEMV_ROWS_PER_TG = GEMV_ROWS_PER_SG * GEMV_SG_PER_TG;
constant constexpr uint GEMV_THREADS_PER_TG = GEMV_SG_PER_TG * 32;

// ---- helpers shared by the K-quant kernels ---------------------------

// f16 bits -> f32 for a 2-byte-aligned load.
inline float f16_at(device const uchar* p) {
    return float(*reinterpret_cast<device const half*>(p));
}

// Byte k of a 12-byte scales array that was loaded as three uints.
inline uint k4_byte(uint3 s, uint k) {
    return (s[k >> 2] >> (8 * (k & 3))) & 0xFFu;
}

// ggml's get_scale_min_k4: 6-bit scale and min for sub-block j (0..8) of
// a Q4_K / Q5_K block. Same packing as `aalpaca_quant::q4_k::scale_min_q4_k`.
inline void scale_min_k4(uint j, uint3 s, thread float& sc, thread float& mn) {
    if (j < 4) {
        sc = float(k4_byte(s, j) & 63u);
        mn = float(k4_byte(s, j + 4) & 63u);
    } else {
        const uint a = k4_byte(s, j + 4);
        sc = float((a & 0xFu) | ((k4_byte(s, j - 4) >> 6) << 4));
        mn = float((a >> 4) | ((k4_byte(s, j) >> 6) << 4));
    }
}

// Sum of the 4 lanes of a float4.
inline float hsum(float4 v) {
    return (v.x + v.y) + (v.z + v.w);
}
