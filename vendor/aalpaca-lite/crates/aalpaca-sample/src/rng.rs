//! SplitMix64 PRNG.
//!
//! Tiny, seedable, statistically fine for sampling. Not cryptographic.
//! Reference: <https://prng.di.unimi.it/splitmix64.c>.

/// SplitMix64 state.
#[derive(Debug, Clone)]
pub struct Rng {
    state: u64,
}

const GOLDEN_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

impl Rng {
    pub fn from_seed(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(GOLDEN_GAMMA);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform `f32` in `[0, 1)` with 24 bits of precision.
    pub fn next_unit_f32(&mut self) -> f32 {
        // Take the high 24 bits to get 24-bit precision.
        ((self.next_u64() >> 40) as f32) * (1.0 / (1u32 << 24) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_produces_same_sequence() {
        let mut a = Rng::from_seed(42);
        let mut b = Rng::from_seed(42);
        for _ in 0..16 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn different_seeds_diverge_quickly() {
        let mut a = Rng::from_seed(1);
        let mut b = Rng::from_seed(2);
        // Not a strict guarantee, but SplitMix64 mixes well enough that the
        // first output already differs.
        assert_ne!(a.next_u64(), b.next_u64());
    }

    #[test]
    fn unit_f32_in_range() {
        let mut r = Rng::from_seed(7);
        for _ in 0..1000 {
            let v = r.next_unit_f32();
            assert!((0.0..1.0).contains(&v), "out of range: {v}");
        }
    }

    #[test]
    fn unit_f32_covers_distribution() {
        // Sanity check: 1000 samples should span well below 0.1 and above 0.9.
        let mut r = Rng::from_seed(12345);
        let mut lo = false;
        let mut hi = false;
        for _ in 0..1000 {
            let v = r.next_unit_f32();
            if v < 0.1 {
                lo = true;
            }
            if v > 0.9 {
                hi = true;
            }
            if lo && hi {
                return;
            }
        }
        panic!("distribution didn't cover tails: lo={lo} hi={hi}");
    }
}
