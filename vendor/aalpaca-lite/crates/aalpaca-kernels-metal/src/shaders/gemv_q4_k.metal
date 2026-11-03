// Q4_K matvec. Per element: y = d * sc_j * q - dmin * min_j, with q a 4-bit
// nibble and (sc_j, min_j) the 6-bit sub-block pair. Over a lane's span
// that factors as  d*sc*dot(q, x) - dmin*min*sum(x), so each lane keeps a
// q·x and a Σx per sub-block instead of dequantizing.
//
// Lane layout, four blocks per sweep, eight lanes per block, 32 elements
// per lane: `iq` picks qs chunk iq (sub-blocks 2iq, 2iq+1 via low / high
// nibbles) *and* chunk iq+2 (sub-blocks 2iq+4, 2iq+5); `ir` picks the
// 8-byte span inside each. Every qs byte is read exactly once per row and
// the per-row fixed cost (header load, scale unpack, accumulate) is paid
// once per 32 weights — that, not bytes, is what bounds a 4.5-bit kernel.
//
// Q4_K blocks are 144 bytes so bases are 16-byte aligned: the header
// (d, dmin, 12 scale bytes) is one uint4 load and each 8-byte qs span one
// uint2 load. The four (scale, min) pairs a lane needs come out of three
// packed 16-bit fields with masks (ggml's kmask trick), no byte loop.
// The kernel body lives in gemv_rows.metal (gemv_rows_q4_k), shared with
// the fused multi-segment kernel.
