//! Who holds which device memory.
//!
//! Every buffer this crate allocates or imports is charged, for its whole
//! life, to the process total ([`allocated_bytes`]) and to the
//! [`MemoryAccount`] current on the allocating thread, if any. The engine
//! opens an account per model and runs the model's load (and any later
//! allocation the model makes, such as a prefix-cache snapshot) inside
//! [`MemoryAccount::charge`], so the runner can read what each resident
//! model holds without the kernels knowing what a model is. A buffer
//! returns its bytes to the account it was charged to when it drops,
//! whichever thread drops it.
//!
//! No `unsafe` here: atomics and a thread-local.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Bytes held by every live buffer of this crate, in this process.
static TOTAL: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static CURRENT: RefCell<Option<MemoryAccount>> = const { RefCell::new(None) };
}

/// A running total of the device bytes charged to one owner (a model).
/// Cheap to clone; clones share the total.
#[derive(Debug, Clone, Default)]
pub struct MemoryAccount(Arc<AtomicU64>);

impl MemoryAccount {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes held right now by live buffers charged to this account.
    pub fn bytes(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    /// The account allocations on this thread are charged to, if any.
    pub fn current() -> Option<Self> {
        CURRENT.with(|c| c.borrow().clone())
    }

    /// Run `f` with this account current on this thread: every buffer
    /// `f` allocates here is charged to it. Nests (the previous account
    /// is restored afterwards, also on a panic).
    pub fn charge<R>(&self, f: impl FnOnce() -> R) -> R {
        struct Restore(Option<MemoryAccount>);
        impl Drop for Restore {
            fn drop(&mut self) {
                let prev = self.0.take();
                CURRENT.with(|c| *c.borrow_mut() = prev);
            }
        }
        let prev = CURRENT.with(|c| c.borrow_mut().replace(self.clone()));
        let _restore = Restore(prev);
        f()
    }
}

/// Bytes held by every live buffer of this crate in this process,
/// whichever account they were charged to (or none).
pub fn allocated_bytes() -> u64 {
    TOTAL.load(Ordering::Relaxed)
}

/// One buffer's charge: taken at allocation, given back on drop.
#[derive(Debug)]
pub(crate) struct Charge {
    account: Option<MemoryAccount>,
    bytes: u64,
}

impl Charge {
    /// Charge `bytes` to the process total and the current account.
    pub(crate) fn new(bytes: u64) -> Self {
        TOTAL.fetch_add(bytes, Ordering::Relaxed);
        let account = MemoryAccount::current();
        if let Some(a) = &account {
            a.0.fetch_add(bytes, Ordering::Relaxed);
        }
        Self { account, bytes }
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        TOTAL.fetch_sub(self.bytes, Ordering::Relaxed);
        if let Some(a) = &self.account {
            a.0.fetch_sub(self.bytes, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_charge_goes_to_the_current_account_and_comes_back_on_drop() {
        let a = MemoryAccount::new();
        let b = MemoryAccount::new();
        let (in_a, in_b) = a.charge(|| {
            let in_a = Charge::new(100);
            // Nested: the inner account is current, then `a` again.
            let in_b = b.charge(|| Charge::new(40));
            let again = Charge::new(1);
            drop(again);
            (in_a, in_b)
        });
        assert_eq!(a.bytes(), 100);
        assert_eq!(b.bytes(), 40);
        assert!(MemoryAccount::current().is_none(), "restored");
        // Dropped on another thread: still returned to its own account.
        std::thread::spawn(move || drop(in_a)).join().unwrap();
        assert_eq!(a.bytes(), 0);
        drop(in_b);
        assert_eq!(b.bytes(), 0);
    }

    #[test]
    fn the_account_is_per_thread() {
        let a = MemoryAccount::new();
        a.charge(|| {
            let other = std::thread::spawn(MemoryAccount::current).join().unwrap();
            assert!(other.is_none());
            assert!(MemoryAccount::current().is_some());
        });
    }

    #[test]
    fn a_panic_inside_charge_restores_the_previous_account() {
        let a = MemoryAccount::new();
        let r = std::panic::catch_unwind(|| a.charge(|| panic!("load failed")));
        assert!(r.is_err());
        assert!(MemoryAccount::current().is_none());
    }
}
