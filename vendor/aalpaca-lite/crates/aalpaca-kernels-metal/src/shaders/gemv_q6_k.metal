// Q6_K matvec. q = ((ql nibble) | (qh 2-bit pair << 4)) - 32, y = d * sc * q,
// with 16 int8 sub-block scales. Each 128-element half of the block
// interleaves four 32-element runs: run k of half h takes its low bits from
// ql[h*64 + l (+32 for k odd)] (low nibble for k<2, high for k>=2) and its
// high bits from qh[h*32 + l] bits 2k..2k+1.
//
// Lane layout, one block per sweep: `half_sel` picks the half, `l0` a pair
// of adjacent l values, so a lane owns 8 elements (2 l × 4 runs) and reads
// two bytes from each of ql-lo, ql-hi, and qh. Blocks are 210 bytes, only
// 2-byte aligned, hence ushort loads.
// The kernel body lives in gemv_rows.metal (gemv_rows_q6_k), shared with
// the fused multi-segment kernel.
