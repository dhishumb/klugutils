//! KLUDGE-MOVED: the two `aalpaca-registry` types the Metal path reads
//! (`GpuTuning`, `KvCacheType`), verbatim minus their serde derives; the
//! registry crate itself (model TOMLs, catalogs) is cut.

/// Element type of the K/V cache.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KvCacheType {
    /// Four bytes an element; the same numbers the CPU path keeps.
    #[default]
    F32,
    /// Two bytes an element: half the memory and attention bandwidth.
    F16,
}

impl KvCacheType {
    /// Bytes per cached element.
    pub fn bytes(self) -> usize {
        match self {
            Self::F32 => 4,
            Self::F16 => 2,
        }
    }

    /// The TOML spelling, for logs.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F16 => "f16",
        }
    }
}

/// How the Metal path calibrates its kernels for the device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GpuTuning {
    /// Cached measurement when there is one, measured once otherwise.
    #[default]
    Auto,
    /// Measure again and replace the cache.
    Measure,
    /// Built-in defaults, no measurement.
    Off,
}
