//! Portable kernels and OS-primitive wrappers for aalpaca.
//!
//! This is the only crate in the workspace where `unsafe` is permitted; every
//! other crate carries `#![forbid(unsafe_code)]`. Anything that requires raw
//! pointers, SIMD intrinsics, or OS-primitive calls (mmap, FFI) lives here
//! behind a safe public API.
//!
//! Public surface today:
//! - [`mmap::ReadMmap`] — safe wrapper around `memmap2::Mmap` for read-only
//!   files. Holds the underlying `File` for the lifetime of the mapping.

pub mod gemm;
// The AVX-512 intrinsics set the workspace's Rust floor (1.89); clippy.toml
// keeps the other MSRV-gated lints at the old floor.
#[cfg(target_arch = "x86_64")]
#[clippy::msrv = "1.89"]
mod gemm_avx512;
pub mod matmul;
#[cfg(target_arch = "x86_64")]
#[clippy::msrv = "1.89"]
mod matmul_avx512;
pub mod mmap;
pub mod softmax;
