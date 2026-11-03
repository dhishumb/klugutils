// Kernels the image encoder (the Gemma 4 vision tower) needs beyond the
// decoder's: RoPE at per-row positions over part of each head (the
// tower's 2D rotation is two of these, the column on the first half of
// a head and the row on the second), a strided row copy that pads heads
// to a width the attention kernels serve, and the 3x3 average pool with
// the projector's standardisation. The engine's CPU encoder is the
// oracle in the tests.

struct RopeRowsParams {
    uint n_heads;
    uint head_dim;
    uint rope_dim;      // elements rotated per head; pairs = rope_dim / 2
    uint offset;        // first rotated element of each head
    uint rows;
};

// NeoX rotation, pairs (offset + k, offset + k + rope_dim/2), of every
// head of row r at table row pos[r]. The (cos, sin) table is the one
// `ops::rope_table` builds, so the GPU never evaluates sin/cos itself.
kernel void rope_rows_f32(
    device float*            x     [[buffer(0)]],
    device const float2*     table [[buffer(1)]],
    device const uint*       pos   [[buffer(2)]],
    constant RopeRowsParams& p     [[buffer(3)]],
    uint2 gid [[thread_position_in_grid]])
{
    const uint half_dim = p.rope_dim / 2;
    const uint n = p.n_heads * half_dim;
    if (gid.x >= n || gid.y >= p.rows) {
        return;
    }
    const uint h = gid.x / half_dim;
    const uint k = gid.x % half_dim;
    const uint row = gid.y;
    const float2 cs = table[pos[row] * half_dim + k];
    device float* xr = x + (ulong)row * p.n_heads * p.head_dim;
    const uint i0 = h * p.head_dim + p.offset + k;
    const uint i1 = i0 + half_dim;
    const float a = xr[i0];
    const float b = xr[i1];
    xr[i0] = a * cs.x - b * cs.y;
    xr[i1] = a * cs.y + b * cs.x;
}

struct CopyRowsParams {
    uint rows;
    uint cols;          // elements copied per row
    uint src_stride;
    uint dst_stride;
    uint dst_cols;      // elements written per row; cols..dst_cols are zero
};

// dst[r][c] = c < cols ? src[r][c] : 0, for c < dst_cols.
kernel void copy_rows_f32(
    device const float*      src [[buffer(0)]],
    device float*            dst [[buffer(1)]],
    constant CopyRowsParams& p   [[buffer(2)]],
    uint2 gid [[thread_position_in_grid]])
{
    if (gid.x >= p.dst_cols || gid.y >= p.rows) {
        return;
    }
    const float v = gid.x < p.cols ? src[(ulong)gid.y * p.src_stride + gid.x] : 0.0f;
    dst[(ulong)gid.y * p.dst_stride + gid.x] = v;
}

struct PoolParams {
    uint n;             // row width
    uint nx;            // patches per row of the grid
    uint ny;            // rows of the grid
    uint k;             // pool kernel and stride
    float scale;        // applied to the mean
};

// Rows are patches in raster order (row-major over an nx x ny grid).
// Output row (my * nx/k + mx), element c:
//   ((sum of the k x k block) / (k * k) * scale - bias[c]) * std_scale[c]
// summed ky-major, as ggml's average pool does.
kernel void pool_std_f32(
    device const float*  x      [[buffer(0)]],
    device const float*  bias   [[buffer(1)]],
    device const float*  sscale [[buffer(2)]],
    device float*        out    [[buffer(3)]],
    constant PoolParams& p      [[buffer(4)]],
    uint2 gid [[thread_position_in_grid]])
{
    const uint mxn = p.nx / p.k;
    const uint myn = p.ny / p.k;
    if (gid.x >= p.n || gid.y >= mxn * myn) {
        return;
    }
    const uint my = gid.y / mxn;
    const uint mx = gid.y % mxn;
    float s = 0.0f;
    for (uint ky = 0; ky < p.k; ++ky) {
        for (uint kx = 0; kx < p.k; ++kx) {
            const uint src = (my * p.k + ky) * p.nx + mx * p.k + kx;
            s += x[(ulong)src * p.n + gid.x];
        }
    }
    const float v = s / float(p.k * p.k) * p.scale;
    out[(ulong)gid.y * p.n + gid.x] = (v - bias[gid.x]) * sscale[gid.x];
}
