// Q3_K matvec. q = ((qs[l] >> 2j) & 3) - (hmask[l] & (1 << (outer*4 + j)) ? 0 : 4),
// y = d * (scale_sb - 32) * q, with 16 6-bit scales packed into 12 bytes.
// Half `outer` (128 elements) has four 32-element runs j, each taking its
// 2-bit field j from qs[outer*32 + l]; the scale for run j covers l < 16
// (sub-block outer*8 + 2j) and l >= 16 (sub-block outer*8 + 2j + 1).
//
// Lane layout, two blocks per sweep, sixteen lanes per block: `outer` =
// half, `l0` = four adjacent l values, so a lane owns 16 elements (4 l ×
// 4 runs) from 4 qs bytes and 4 hmask bytes; each run reads its own hmask
// bit, one per 32-element run across the block as in ggml. Blocks are 110
// bytes, only 2-byte aligned, hence ushort loads. Scale unpacking is the expensive
// part of this format, so each lane unpacks just one of the 16 scales
// (index `lane & 15`) and the four a lane needs arrive by simd_shuffle.
// The kernel body lives in gemv_rows.metal (gemv_rows_q3_k), shared with
// the fused multi-segment kernel.
