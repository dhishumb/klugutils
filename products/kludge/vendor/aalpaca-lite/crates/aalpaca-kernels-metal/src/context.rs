//! Device, queue, library, and pipeline cache.

use std::collections::HashMap;
use std::sync::Mutex;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSRange, NSString};
use objc2_metal::{
    MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder,
    MTLCommandQueue, MTLCommonCounterSetTimestamp, MTLComputeCommandEncoder,
    MTLComputePassDescriptor, MTLComputePipelineState, MTLCounterResultTimestamp,
    MTLCounterSampleBuffer, MTLCounterSampleBufferDescriptor, MTLCounterSamplingPoint,
    MTLCounterSet, MTLCreateSystemDefaultDevice, MTLDevice, MTLGPUFamily, MTLLibrary, MTLSize,
    MTLStorageMode,
};

use crate::buffer::BufferSlice;
use crate::{MetalError, SHADER_SOURCE};

type Device = ProtocolObject<dyn MTLDevice>;
type Queue = ProtocolObject<dyn MTLCommandQueue>;
type Library = ProtocolObject<dyn MTLLibrary>;
type Pipeline = ProtocolObject<dyn MTLComputePipelineState>;

/// One per process (or per model — they're cheap). Holds the device,
/// a single command queue, the compiled shader library, and a cache of
/// compute pipeline states keyed by kernel name.
pub struct MetalContext {
    device: Retained<Device>,
    queue: Retained<Queue>,
    library: Retained<Library>,
    pipelines: Mutex<HashMap<&'static str, Retained<Pipeline>>>,
}

// SAFETY: Metal device, queue, library, and pipeline-state objects are
// documented by Apple as thread-safe; command buffers and encoders (which
// are *not*) are never stored in the context.
unsafe impl Send for MetalContext {}
unsafe impl Sync for MetalContext {}

impl MetalContext {
    /// Grab the system default device and compile the shader library.
    /// Compilation is a few hundred milliseconds the first time the
    /// framework sees this source and is cached by the OS afterwards.
    pub fn new() -> Result<Self, MetalError> {
        let device = MTLCreateSystemDefaultDevice().ok_or(MetalError::NoDevice)?;
        // Every kernel here multiplies through `simdgroup_matrix`, which
        // arrived with Apple GPU family 7 (A14, M1). Older phones and
        // Intel Macs would fail at shader compile time with a message
        // about the type; say what is missing instead so the engine's
        // `backend = "auto"` takes the CPU path.
        if !device.supportsFamily(MTLGPUFamily::Apple7) {
            return Err(MetalError::Unsupported(format!(
                "{} is below Apple GPU family 7 (A14 / M1); the kernels need simdgroup_matrix",
                device.name()
            )));
        }
        let queue = device.newCommandQueue().ok_or(MetalError::NoDevice)?;
        let source = NSString::from_str(SHADER_SOURCE);
        let library = device
            .newLibraryWithSource_options_error(&source, None)
            .map_err(|e| MetalError::Compile(e.localizedDescription().to_string()))?;
        Ok(Self {
            device,
            queue,
            library,
            pipelines: Mutex::new(HashMap::new()),
        })
    }

    /// Human-readable device name, e.g. `Apple M1 Max`.
    pub fn device_name(&self) -> String {
        self.device.name().to_string()
    }

    /// `recommendedMaxWorkingSetSize`: the bytes of resources the device
    /// can keep resident without overcommitting (on unified memory, the
    /// share of RAM the GPU may use well).
    pub fn recommended_max_working_set_size(&self) -> u64 {
        self.device.recommendedMaxWorkingSetSize()
    }

    /// `hasUnifiedMemory`: the GPU's memory is the host's RAM (every
    /// Apple-silicon device), so what the GPU holds is what the host
    /// does not have.
    pub fn has_unified_memory(&self) -> bool {
        self.device.hasUnifiedMemory()
    }

    pub(crate) fn device(&self) -> &Device {
        &self.device
    }

    /// Pipeline state for a kernel in the library, created on first use.
    pub fn pipeline(&self, name: &'static str) -> Result<Retained<Pipeline>, MetalError> {
        if let Some(p) = self
            .pipelines
            .lock()
            .expect("pipeline cache poisoned")
            .get(name)
        {
            return Ok(p.clone());
        }
        let func = self
            .library
            .newFunctionWithName(&NSString::from_str(name))
            .ok_or_else(|| MetalError::Pipeline(format!("no kernel named {name} in library")))?;
        let pipeline = self
            .device
            .newComputePipelineStateWithFunction_error(&func)
            .map_err(|e| MetalError::Pipeline(format!("{name}: {}", e.localizedDescription())))?;
        self.pipelines
            .lock()
            .expect("pipeline cache poisoned")
            .insert(name, pipeline.clone());
        Ok(pipeline)
    }

    /// `(max_total_threads_per_threadgroup, static_threadgroup_memory_bytes)`
    /// for a kernel, as compiled for this device. A kernel dispatched with
    /// more threads per threadgroup than the first number is undefined
    /// behaviour, so wrappers of register-heavy kernels check it.
    pub fn pipeline_limits(&self, name: &'static str) -> Result<(usize, usize), MetalError> {
        let p = self.pipeline(name)?;
        Ok((
            p.maxTotalThreadsPerThreadgroup(),
            p.staticThreadgroupMemoryLength(),
        ))
    }

    /// Start a command buffer with one compute encoder open. Encode as
    /// many kernels as you like, then [`CommandBatch::run`].
    pub fn begin(&self) -> Result<CommandBatch, MetalError> {
        let buffer = self
            .queue
            .commandBuffer()
            .ok_or_else(|| MetalError::Execution("commandBuffer() returned nil".into()))?;
        let encoder = buffer
            .computeCommandEncoder()
            .ok_or_else(|| MetalError::Execution("computeCommandEncoder() returned nil".into()))?;
        Ok(CommandBatch {
            buffer,
            encoder,
            encoding_ended: false,
            marks: None,
            dispatches: std::cell::Cell::new(0),
            started: std::time::Instant::now(),
        })
    }

    /// Copy `bytes` from each source slice to its destination on the GPU
    /// (a blit pass), synchronously. Used to snapshot and restore KV-cache
    /// rows; ~100 GB/s, so a few hundred megabytes cost milliseconds.
    pub fn blit_copy(
        &self,
        copies: &[(BufferSlice<'_>, BufferSlice<'_>, usize)],
    ) -> Result<GpuTiming, MetalError> {
        for (src, dst, bytes) in copies {
            src.check(*bytes, "blit source")?;
            dst.check(*bytes, "blit destination")?;
        }
        let buffer = self
            .queue
            .commandBuffer()
            .ok_or_else(|| MetalError::Execution("commandBuffer() returned nil".into()))?;
        let blit = buffer
            .blitCommandEncoder()
            .ok_or_else(|| MetalError::Execution("blitCommandEncoder() returned nil".into()))?;
        for (src, dst, bytes) in copies {
            // SAFETY: both ranges were bounds-checked above against live
            // buffers the caller borrows for the duration of this call.
            unsafe {
                blit.copyFromBuffer_sourceOffset_toBuffer_destinationOffset_size(
                    src.raw, src.offset, dst.raw, dst.offset, *bytes,
                );
            }
        }
        blit.endEncoding();
        buffer.commit();
        buffer.waitUntilCompleted();
        if buffer.status() == MTLCommandBufferStatus::Error {
            let msg = buffer
                .error()
                .map(|e| e.localizedDescription().to_string())
                .unwrap_or_else(|| "unknown".into());
            return Err(MetalError::Execution(msg));
        }
        Ok(GpuTiming {
            gpu_seconds: buffer.GPUEndTime() - buffer.GPUStartTime(),
            marks: Vec::new(),
            dispatches: 0,
            encode_seconds: 0.0,
            wait_seconds: 0.0,
            schedule_seconds: 0.0,
            queue_seconds: 0.0,
        })
    }

    /// A GPU-timestamp profiler for up to `marks` marks per batch, or
    /// `None` when the device cannot sample counters at encoder (stage)
    /// boundaries. Used through [`MetalContext::begin_profiled`].
    ///
    /// Apple's M1 family samples at stage boundaries only, so a profiled
    /// batch closes its compute encoder at every mark and opens a new one
    /// whose start / end timestamps land in the sample buffer; the time
    /// between them is that encoder's kernels. Encoders inside one
    /// command buffer run back to back, so the cost is a few
    /// microseconds per mark and no clock ramp.
    pub fn profiler(&self, marks: usize) -> Result<Option<Profiler>, MetalError> {
        if !self
            .device
            .supportsCounterSampling(MTLCounterSamplingPoint::AtStageBoundary)
        {
            return Ok(None);
        }
        let samples = 2 * (marks + 1);
        let Some(sets) = self.device.counterSets() else {
            return Ok(None);
        };
        // SAFETY: reading a framework-defined static string constant.
        let want = unsafe { MTLCommonCounterSetTimestamp }.to_string();
        let Some(set) = sets.iter().find(|s| s.name().to_string() == want) else {
            return Ok(None);
        };
        let desc = MTLCounterSampleBufferDescriptor::new();
        desc.setCounterSet(Some(&set));
        desc.setStorageMode(MTLStorageMode::Shared);
        // SAFETY: a plain property set on a descriptor we own.
        unsafe { desc.setSampleCount(samples) };
        let buffer = self
            .device
            .newCounterSampleBufferWithDescriptor_error(&desc)
            .map_err(|e| MetalError::Execution(format!("counter sample buffer: {e}")))?;
        Ok(Some(Profiler {
            buffer,
            capacity: samples,
        }))
    }

    /// Like [`begin`](Self::begin), but every [`CommandBatch::mark`] records
    /// a GPU timestamp and [`GpuTiming::marks`] reports the time between
    /// consecutive marks (the first covers everything before it).
    pub fn begin_profiled(&self, prof: &Profiler) -> Result<CommandBatch, MetalError> {
        let buffer = self
            .queue
            .commandBuffer()
            .ok_or_else(|| MetalError::Execution("commandBuffer() returned nil".into()))?;
        let encoder = profiled_encoder(&buffer, &prof.buffer, 0)?;
        Ok(CommandBatch {
            buffer,
            encoder,
            encoding_ended: false,
            marks: Some(Marks {
                buffer: prof.buffer.clone(),
                capacity: prof.capacity,
                names: Vec::new(),
            }),
            dispatches: std::cell::Cell::new(0),
            started: std::time::Instant::now(),
        })
    }
}

/// A compute encoder whose start and end timestamps are written to
/// sample slots `2 * k` and `2 * k + 1`.
fn profiled_encoder(
    buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    samples: &ProtocolObject<dyn MTLCounterSampleBuffer>,
    k: usize,
) -> Result<Retained<ProtocolObject<dyn MTLComputeCommandEncoder>>, MetalError> {
    let desc = MTLComputePassDescriptor::new();
    // SAFETY: attachment 0 always exists on a fresh descriptor; the
    // sample indices are within the buffer's capacity (checked by `mark`).
    unsafe {
        let att = desc.sampleBufferAttachments().objectAtIndexedSubscript(0);
        att.setSampleBuffer(Some(samples));
        att.setStartOfEncoderSampleIndex(2 * k);
        att.setEndOfEncoderSampleIndex(2 * k + 1);
    }
    buffer
        .computeCommandEncoderWithDescriptor(&desc)
        .ok_or_else(|| MetalError::Execution("profiled computeCommandEncoder returned nil".into()))
}

/// Timestamp counter sample buffer, reusable across batches.
pub struct Profiler {
    buffer: Retained<ProtocolObject<dyn MTLCounterSampleBuffer>>,
    capacity: usize,
}

// SAFETY: a counter sample buffer is a device-owned resource like a
// MTLBuffer; it is only ever touched from the thread that holds the
// forward pass's mutex (sampling on that thread's encoder, resolving
// after the command buffer completed). Sharing the handle is safe; the
// accesses are serialised by that mutex.
unsafe impl Send for Profiler {}
unsafe impl Sync for Profiler {}

struct Marks {
    buffer: Retained<ProtocolObject<dyn MTLCounterSampleBuffer>>,
    capacity: usize,
    names: Vec<&'static str>,
}

/// An open command buffer + compute encoder. Dropping without `run`
/// discards the work. Not `Send`: Metal encoders are single-thread.
pub struct CommandBatch {
    buffer: Retained<ProtocolObject<dyn MTLCommandBuffer>>,
    encoder: Retained<ProtocolObject<dyn MTLComputeCommandEncoder>>,
    /// Set once `endEncoding` has been called. Metal aborts the process
    /// if an encoder is released while still open, so `Drop` closes it.
    encoding_ended: bool,
    marks: Option<Marks>,
    /// Kernels dispatched into this batch so far (reported by `run`).
    dispatches: std::cell::Cell<u32>,
    /// When the batch was opened (its encode time ends at `run`).
    started: std::time::Instant,
}

impl Drop for CommandBatch {
    fn drop(&mut self) {
        if !self.encoding_ended {
            self.encoder.endEncoding();
            self.encoding_ended = true;
        }
        // An un-run buffer is simply never committed; nothing to undo.
    }
}

/// GPU-side timing of a completed batch, from the command buffer's own
/// start/end timestamps. Excludes CPU encode + submit overhead.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuTiming {
    pub gpu_seconds: f64,
    /// Profiled batches only: `(mark name, seconds since the previous
    /// mark)`, in encode order.
    pub marks: Vec<(&'static str, f64)>,
    /// Kernel dispatches the batch ran (0 for a blit pass).
    pub dispatches: u32,
    /// CPU wall time from opening the batch to `commit` (encoding, plus
    /// whatever the caller did between encodes).
    pub encode_seconds: f64,
    /// CPU wall time from `commit` until the buffer completed; the part
    /// of it outside `gpu_seconds` is submission and completion latency.
    pub wait_seconds: f64,
    /// The driver's CPU-side scheduling of the buffer (`kernelEndTime -
    /// kernelStartTime`).
    pub schedule_seconds: f64,
    /// From the end of scheduling to the GPU starting the buffer
    /// (`GPUStartTime - kernelEndTime`).
    pub queue_seconds: f64,
}

impl CommandBatch {
    /// Profiled batches: name the work encoded since the previous mark
    /// and start timing the next stretch. A no-op on ordinary batches.
    /// Marks beyond the profiler's capacity are dropped (their work is
    /// still encoded, just not attributed).
    pub fn mark(&mut self, name: &'static str) {
        let Some(m) = &mut self.marks else {
            return;
        };
        if 2 * (m.names.len() + 2) > m.capacity {
            return;
        }
        m.names.push(name);
        let k = m.names.len();
        self.encoder.endEncoding();
        match profiled_encoder(&self.buffer, &m.buffer, k) {
            Ok(enc) => self.encoder = enc,
            Err(_) => {
                // Fall back to an unprofiled encoder so the batch stays usable.
                self.encoder = self
                    .buffer
                    .computeCommandEncoder()
                    .expect("computeCommandEncoder after endEncoding");
                self.marks = None;
            }
        }
    }

    pub(crate) fn set_pipeline(&self, pipeline: &Retained<Pipeline>) {
        self.encoder.setComputePipelineState(pipeline);
    }

    /// Bind a buffer slice at `index`. The slice's buffer is kept alive by
    /// the caller for the duration of the batch (every encode_* function
    /// borrows its buffers and the batch is run synchronously).
    pub(crate) fn set_slice(&self, slice: BufferSlice<'_>, index: usize) {
        // SAFETY: `slice.raw` is a live MTLBuffer borrowed for this call;
        // Metal retains it for the command buffer's lifetime once bound.
        // Offsets are bounds-checked by the kernel wrappers before binding.
        unsafe {
            self.encoder
                .setBuffer_offset_atIndex(Some(slice.raw), slice.offset, index);
        }
    }

    /// Bind a small `#[repr(C)]` parameter block by value at `index`.
    pub(crate) fn set_value<T: Copy>(&self, value: &T, index: usize) {
        // SAFETY: `value` is a live, initialised `T`; Metal copies
        // `size_of::<T>()` bytes out of it during this call and does not
        // retain the pointer.
        unsafe {
            self.encoder.setBytes_length_atIndex(
                core::ptr::NonNull::from(value).cast(),
                core::mem::size_of::<T>(),
                index,
            );
        }
    }

    /// Dispatch `groups` threadgroups of `per_group` threads.
    pub(crate) fn dispatch_groups(
        &self,
        groups: (usize, usize, usize),
        per_group: (usize, usize, usize),
    ) {
        self.dispatches.set(self.dispatches.get() + 1);
        self.encoder.dispatchThreadgroups_threadsPerThreadgroup(
            MTLSize {
                width: groups.0,
                height: groups.1,
                depth: groups.2,
            },
            MTLSize {
                width: per_group.0,
                height: per_group.1,
                depth: per_group.2,
            },
        );
    }

    /// Dispatch a grid of exactly `grid` threads (non-uniform threadgroups
    /// are fine on Apple GPUs); kernels still bounds-check `gid`.
    pub(crate) fn dispatch_threads(
        &self,
        grid: (usize, usize, usize),
        per_group: (usize, usize, usize),
    ) {
        self.dispatches.set(self.dispatches.get() + 1);
        self.encoder.dispatchThreads_threadsPerThreadgroup(
            MTLSize {
                width: grid.0,
                height: grid.1,
                depth: grid.2,
            },
            MTLSize {
                width: per_group.0,
                height: per_group.1,
                depth: per_group.2,
            },
        );
    }

    /// End encoding, commit, block until the GPU is done, and surface any
    /// execution error. Returns the GPU-side elapsed time.
    pub fn run(mut self) -> Result<GpuTiming, MetalError> {
        self.encoder.endEncoding();
        self.encoding_ended = true;
        let committed = std::time::Instant::now();
        self.buffer.commit();
        self.buffer.waitUntilCompleted();
        let wait_seconds = committed.elapsed().as_secs_f64();
        let encode_seconds = committed.duration_since(self.started).as_secs_f64();
        if self.buffer.status() == MTLCommandBufferStatus::Error {
            let msg = self
                .buffer
                .error()
                .map(|e| e.localizedDescription().to_string())
                .unwrap_or_else(|| "unknown".into());
            return Err(MetalError::Execution(msg));
        }
        let gpu_seconds = self.buffer.GPUEndTime() - self.buffer.GPUStartTime();
        let schedule_seconds = self.buffer.kernelEndTime() - self.buffer.kernelStartTime();
        let queue_seconds = self.buffer.GPUStartTime() - self.buffer.kernelEndTime();
        let mut marks = Vec::new();
        if let Some(m) = &self.marks {
            // Encoders 0..=names.len(); the last one (after the final mark)
            // is unnamed and usually empty.
            let n = 2 * (m.names.len() + 1);
            // SAFETY: the range lies within the samples this batch wrote.
            let data = unsafe { m.buffer.resolveCounterRange(NSRange::new(0, n)) };
            if let Some(data) = data {
                let bytes = data.to_vec();
                let stamps: Vec<u64> = bytes
                    .chunks_exact(std::mem::size_of::<MTLCounterResultTimestamp>())
                    .map(|c| u64::from_le_bytes(c[..8].try_into().unwrap()))
                    .collect();
                // The trailing unnamed encoder may be empty (zero stamps);
                // span the named ones.
                let last = 2 * m.names.len() - 1;
                if stamps.len() == n && !m.names.is_empty() && stamps[last] > stamps[0] {
                    // GPU timebase ticks; scale so the named span equals the
                    // buffer's GPU time (they differ only by encoder gaps).
                    let scale = gpu_seconds / (stamps[last] - stamps[0]) as f64;
                    for (k, name) in m.names.iter().enumerate() {
                        let dt = stamps[2 * k + 1].saturating_sub(stamps[2 * k]);
                        marks.push((*name, dt as f64 * scale));
                    }
                }
            }
        }
        Ok(GpuTiming {
            gpu_seconds,
            marks,
            dispatches: self.dispatches.get(),
            encode_seconds,
            wait_seconds,
            schedule_seconds,
            queue_seconds,
        })
    }
}
