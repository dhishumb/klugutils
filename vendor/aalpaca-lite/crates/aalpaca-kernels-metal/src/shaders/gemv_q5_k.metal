// Q5_K matvec: Q4_K plus one high bit per quant from `qh`. Element l of
// sub-block j has its 5th bit at qh[l] bit j. Same lane layout as Q4_K
// (four blocks per sweep, eight lanes per block, 32 elements per lane);
// blocks are 176 bytes so bases stay 16-byte aligned and the lane's eight
// qh bytes are one uint2 load, shared by all four of its sub-blocks.
// The kernel body lives in gemv_rows.metal (gemv_rows_q5_k), shared with
// the fused multi-segment kernel.
