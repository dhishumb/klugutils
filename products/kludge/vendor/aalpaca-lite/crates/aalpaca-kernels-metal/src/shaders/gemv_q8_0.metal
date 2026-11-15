// y[row] = sum_b d_b * sum_i q_{b,i} * x_{b*32+i}   for the decode path.
//
// Bandwidth-bound, so the layout is about load coalescing and reuse:
//
// - Four lanes share one block, each owning 8 of its 32 quants, so one
//   load instruction across the simdgroup touches 8 consecutive blocks
//   (~5 cache lines) instead of 32 scattered 34-byte spans.
// - A simdgroup owns GEMV_ROWS_PER_SG rows and walks them together, so
//   the 8 `x` values a lane needs are loaded once per sweep and reused
//   for every row.
// - Block offsets are multiples of 34 from a row start that is itself a
//   multiple of 34: always 2-byte aligned, never reliably 4-byte
//   aligned, hence `half` for the scale and packed loads for quants.
//
// Accumulation order differs from the NEON kernel's four-accumulator
// scheme, so agreement with the CPU is to float tolerance, not bitwise.
// The kernel body lives in gemv_rows.metal (gemv_rows_q8_0), shared with
// the fused multi-segment kernel.
