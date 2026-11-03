// Unquantized matvec for F32 / F16 weights (Qwen 3's F16 V projections,
// MoE routers). Same tiling as the quantized kernels: one simdgroup per
// GEMV_ROWS_PER_SG rows, lanes striding across the row in 4-wide chunks.
// blocks_per_row is n_in (block size 1); n_in must be a multiple of 4.
// Bodies in gemv_rows.metal (gemv_rows_f32 / gemv_rows_f16).
