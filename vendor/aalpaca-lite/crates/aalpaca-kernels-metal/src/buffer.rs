//! Buffers. Two kinds:
//!
//! - [`SharedBuffer`]: allocated by Metal in shared storage mode. CPU and
//!   GPU both address it, no copies. Activations, KV cache, params.
//! - [`MappedBuffer`]: wraps memory the process already owns (the GGUF
//!   mmap) with `newBufferWithBytesNoCopy`. Zero-copy weights: the model
//!   is paged in once by the OS and read by the GPU in place.

use core::ffi::c_void;
use core::ptr::NonNull;
use std::any::Any;
use std::sync::Arc;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::{MTLBuffer, MTLDevice, MTLResourceOptions};

use crate::account::Charge;
use crate::{MetalContext, MetalError};

pub(crate) type RawBuffer = ProtocolObject<dyn MTLBuffer>;

const SHARED: MTLResourceOptions = MTLResourceOptions::StorageModeShared;

/// A Metal-allocated buffer in shared storage. Reads and writes from the
/// CPU side go through [`SharedBuffer::as_slice`] / [`SharedBuffer::as_mut_slice`];
/// they are only valid when no command buffer touching this buffer is in
/// flight, which the blocking [`crate::CommandBatch::run`] guarantees.
pub struct SharedBuffer {
    raw: Retained<RawBuffer>,
    len_bytes: usize,
    /// The allocation on the process total and the allocating thread's
    /// account (see [`crate::account`]).
    _charge: Charge,
}

// SAFETY: MTLBuffer objects are documented thread-safe; a SharedBuffer
// is just a retained handle plus a length, and CPU access goes through
// `&self` / `&mut self`, so moving it to another thread is sound.
unsafe impl Send for SharedBuffer {}
unsafe impl Sync for SharedBuffer {}
// SAFETY: as above; the owner is an `Arc<dyn Any + Send + Sync>`.
unsafe impl Send for MappedBuffer {}
unsafe impl Sync for MappedBuffer {}

impl SharedBuffer {
    /// Zero-filled buffer of `len_bytes` bytes (Metal zero-fills new
    /// allocations; we don't rely on it and clear explicitly).
    pub fn zeroed(ctx: &MetalContext, len_bytes: usize) -> Result<Self, MetalError> {
        let len = len_bytes.max(1);
        let raw = ctx
            .device()
            .newBufferWithLength_options(len, SHARED)
            .ok_or_else(|| {
                MetalError::Buffer(format!("newBufferWithLength({len}) returned nil"))
            })?;
        let mut b = Self {
            raw,
            len_bytes,
            _charge: Charge::new(len as u64),
        };
        b.as_mut_bytes().fill(0);
        Ok(b)
    }

    /// Buffer initialised from `bytes` (copied once).
    pub fn from_bytes(ctx: &MetalContext, bytes: &[u8]) -> Result<Self, MetalError> {
        let mut b = Self::zeroed(ctx, bytes.len())?;
        b.as_mut_bytes()[..bytes.len()].copy_from_slice(bytes);
        Ok(b)
    }

    /// Buffer initialised from `f32` values (copied once).
    pub fn from_f32(ctx: &MetalContext, values: &[f32]) -> Result<Self, MetalError> {
        let mut b = Self::zeroed(ctx, values.len() * 4)?;
        b.as_mut_f32().copy_from_slice(values);
        Ok(b)
    }

    pub fn len_bytes(&self) -> usize {
        self.len_bytes
    }

    pub(crate) fn raw(&self) -> &RawBuffer {
        &self.raw
    }

    pub fn as_bytes(&self) -> &[u8] {
        // SAFETY: `contents()` points at `length()` bytes of shared-mode
        // memory owned by `self.raw`, which outlives the returned borrow.
        // No GPU work is in flight (see type docs).
        unsafe {
            core::slice::from_raw_parts(self.raw.contents().as_ptr() as *const u8, self.len_bytes)
        }
    }

    pub fn as_mut_bytes(&mut self) -> &mut [u8] {
        // SAFETY: as above, plus `&mut self` gives exclusive CPU access.
        unsafe {
            core::slice::from_raw_parts_mut(self.raw.contents().as_ptr() as *mut u8, self.len_bytes)
        }
    }

    /// View as `f32`. Metal buffer bases are page-aligned, so the cast is
    /// always aligned; the length is truncated to whole elements.
    pub fn as_f32(&self) -> &[f32] {
        let n = self.len_bytes / 4;
        // SAFETY: page-aligned base, `n * 4 <= len_bytes`, same lifetime
        // argument as `as_bytes`.
        unsafe { core::slice::from_raw_parts(self.raw.contents().as_ptr() as *const f32, n) }
    }

    /// View as `u32` (row indices for gather / scatter).
    pub fn as_mut_u32(&mut self) -> &mut [u32] {
        let n = self.len_bytes / 4;
        // SAFETY: as `as_mut_f32`.
        unsafe { core::slice::from_raw_parts_mut(self.raw.contents().as_ptr() as *mut u32, n) }
    }

    pub fn as_mut_f32(&mut self) -> &mut [f32] {
        let n = self.len_bytes / 4;
        // SAFETY: as `as_f32`, with exclusive access via `&mut self`.
        unsafe { core::slice::from_raw_parts_mut(self.raw.contents().as_ptr() as *mut f32, n) }
    }
}

/// Memory the process already owns, exposed to the GPU without a copy.
///
/// Metal requires the base to be page-aligned and the length to be a
/// whole number of pages. An `mmap` satisfies the first by construction;
/// [`MappedBuffer::wrap`] rounds the length up, which is sound for a
/// mapping because the kernel maps whole pages regardless of file size.
pub struct MappedBuffer {
    raw: Retained<RawBuffer>,
    len_bytes: usize,
    /// Whatever owns the mapped memory, kept alive as long as the buffer.
    _owner: Option<Arc<dyn Any + Send + Sync>>,
    /// The wrapped pages on the process total and the allocating thread's
    /// account: on unified memory they count against the working set.
    _charge: Charge,
}

impl MappedBuffer {
    /// Wrap the bytes of `owner` zero-copy, keeping `owner` alive for as
    /// long as the buffer. Safe: the owner is immutable behind the `Arc`,
    /// so its `as_ref()` slice is stable, and the base is checked to be
    /// page-aligned (an mmap always is; a `Vec` almost never is). The
    /// length is rounded up to a page, which stays inside the mapping
    /// because pages are mapped whole. This is how the engine hands the
    /// whole GGUF mapping to the GPU.
    pub fn from_owner<T>(ctx: &MetalContext, owner: Arc<T>) -> Result<Self, MetalError>
    where
        T: AsRef<[u8]> + Send + Sync + 'static,
    {
        let region: &[u8] = (*owner).as_ref();
        // SAFETY: `region` borrows from `owner`, which we move into the
        // returned buffer, so the memory outlives every use; `T` is behind
        // an `Arc` with no `&mut` access, so it cannot be modified or freed.
        let mut buf = unsafe { Self::wrap(ctx, region) }?;
        buf._owner = Some(owner);
        Ok(buf)
    }

    /// Wrap `region` zero-copy.
    ///
    /// # Safety
    ///
    /// - `region` must be the start of a page-aligned mapping (e.g. the
    ///   slice returned by an mmap wrapper), and the pages covering
    ///   `round_up(region.len(), page_size)` must stay mapped and
    ///   unmodified for as long as the returned buffer, or any command
    ///   buffer that references it, is alive.
    pub unsafe fn wrap(ctx: &MetalContext, region: &[u8]) -> Result<Self, MetalError> {
        let page = page_size();
        let base = region.as_ptr() as usize;
        if base % page != 0 {
            return Err(MetalError::Buffer(format!(
                "no-copy region base {base:#x} is not page-aligned ({page})"
            )));
        }
        let padded = region.len().div_ceil(page) * page;
        let ptr = NonNull::new(base as *mut c_void)
            .ok_or_else(|| MetalError::Buffer("null region".into()))?;
        // SAFETY: the caller upholds the mapping contract above; `ptr` is
        // non-null and page-aligned; no deallocator means Metal never
        // frees memory it doesn't own.
        let raw = unsafe {
            ctx.device()
                .newBufferWithBytesNoCopy_length_options_deallocator(ptr, padded, SHARED, None)
        }
        .ok_or_else(|| {
            MetalError::Buffer(format!(
                "newBufferWithBytesNoCopy({padded} bytes at {base:#x}) returned nil"
            ))
        })?;
        Ok(Self {
            raw,
            len_bytes: region.len(),
            _owner: None,
            _charge: Charge::new(padded as u64),
        })
    }

    /// Length of the wrapped region as given (not the page-rounded size).
    pub fn len_bytes(&self) -> usize {
        self.len_bytes
    }

    pub(crate) fn raw(&self) -> &RawBuffer {
        &self.raw
    }
}

/// A `(buffer, byte offset)` pair naming a tensor inside a larger
/// buffer — the shape every weight takes when the whole GGUF is one
/// mapped buffer.
#[derive(Clone, Copy)]
pub struct BufferSlice<'a> {
    pub(crate) raw: &'a RawBuffer,
    pub offset: usize,
}

impl<'a> BufferSlice<'a> {
    pub fn mapped(buffer: &'a MappedBuffer, offset: usize) -> Self {
        Self {
            raw: buffer.raw(),
            offset,
        }
    }
    pub fn shared(buffer: &'a SharedBuffer, offset: usize) -> Self {
        Self {
            raw: buffer.raw(),
            offset,
        }
    }
    /// Bytes available from `offset` to the end of the underlying buffer.
    pub fn remaining(&self) -> usize {
        self.raw.length().saturating_sub(self.offset)
    }
    /// `(buffer, offset)` as plain numbers: two slices with equal
    /// identities name the same bytes of the same Metal buffer (while
    /// that buffer lives). For caches keyed on an operand.
    pub fn identity(&self) -> (usize, usize) {
        (std::ptr::from_ref(self.raw).addr(), self.offset)
    }
    /// Same buffer, `by` bytes further in.
    pub fn advanced(&self, by: usize) -> Self {
        Self {
            raw: self.raw,
            offset: self.offset + by,
        }
    }
    /// Error unless at least `need` bytes remain. `what` names the operand.
    pub(crate) fn check(&self, need: usize, what: &str) -> Result<(), MetalError> {
        if self.remaining() < need {
            return Err(MetalError::Shape(format!(
                "{what}: need {need} bytes at offset {} but only {} remain",
                self.offset,
                self.remaining()
            )));
        }
        Ok(())
    }
}

impl SharedBuffer {
    /// The whole buffer as a slice operand.
    pub fn slice(&self) -> BufferSlice<'_> {
        BufferSlice::shared(self, 0)
    }
}

impl MappedBuffer {
    /// The whole mapping as a slice operand.
    pub fn slice(&self) -> BufferSlice<'_> {
        BufferSlice::mapped(self, 0)
    }
}

fn page_size() -> usize {
    // SAFETY: `getpagesize` has no preconditions.
    unsafe extern "C" {
        fn getpagesize() -> i32;
    }
    // SAFETY: plain libc call, always succeeds.
    let n = unsafe { getpagesize() };
    usize::try_from(n).unwrap_or(4096)
}
