//! What a loaded model holds on the device.
//!
//! A [`MemoryAccount`] collects the device bytes one model allocates on
//! the Metal path: the kernels charge every buffer to the account current
//! on the allocating thread, and the model runs its load (and later
//! allocations, such as prefix-cache snapshots) inside
//! [`MemoryAccount::charge`]. [`crate::Model::resident_bytes`] reads it.
//!
//! KLUDGE-CUT from upstream's `memory.rs`: the Vulkan half, the device /
//! CPU budgets (`device_memory_budget`, `cpu_memory_budget`, ...) and the
//! `/proc` readers - the runner's admission checks they served are gone.

/// Device bytes charged to one model. Cheap to clone; clones share the
/// totals. Without a GPU path it holds nothing and reads 0.
#[derive(Debug, Clone, Default)]
pub struct MemoryAccount {
    #[cfg(feature = "metal")]
    metal: aalpaca_kernels_metal::MemoryAccount,
}

impl MemoryAccount {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes held right now by live device buffers charged to it.
    pub fn bytes(&self) -> u64 {
        #[allow(unused_mut)]
        let mut total = 0u64;
        #[cfg(feature = "metal")]
        {
            total += self.metal.bytes();
        }
        total
    }

    /// Run `f` with this account current on this thread: every device
    /// buffer `f` allocates here is charged to it.
    pub fn charge<R>(&self, f: impl FnOnce() -> R) -> R {
        #[cfg(feature = "metal")]
        let f = {
            let a = self.metal.clone();
            move || a.charge(f)
        };
        f()
    }

    /// The account current on this thread, if [`Self::charge`] is
    /// running further up the stack.
    pub fn current() -> Option<Self> {
        #[cfg(feature = "metal")]
        {
            aalpaca_kernels_metal::MemoryAccount::current().map(|metal| Self { metal })
        }
        #[cfg(not(feature = "metal"))]
        {
            None
        }
    }
}

/// Device bytes held by every live GPU buffer in this process, whichever
/// model they belong to (0 without a GPU path).
pub fn process_device_bytes() -> u64 {
    #[cfg(feature = "metal")]
    {
        aalpaca_kernels_metal::allocated_bytes()
    }
    #[cfg(not(feature = "metal"))]
    {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_reads_zero_until_something_is_charged() {
        let a = MemoryAccount::new();
        assert_eq!(a.bytes(), 0);
        assert!(MemoryAccount::current().is_none());
        let inside = a.charge(|| MemoryAccount::current().is_some());
        assert_eq!(inside, cfg!(feature = "metal"));
    }
}
