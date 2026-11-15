//! The embedder boundary: the index needs one vector per text and knows
//! nothing of where it comes from (kludge-agents implements this for
//! its `EmbeddingClient`; tests use [`HashEmbedder`]).

/// Turns text into one vector. Blocking: the index runs on a worker.
pub trait Embedder: Send + Sync {
    /// One vector for `text`, blocking the caller (the index runs on a
    /// worker; the implementation may `block_on`).
    fn embed(&self, text: &str) -> Result<Vec<f32>, String>;
    /// Like `embed`, but never loads a model (`Err` when not resident).
    fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String>;
    /// Whether a vector is available without loading anything.
    fn is_resident(&self) -> bool;
    /// Why nothing can be embedded (a disabled backend, a failed model
    /// load), when that is so.
    fn unavailable_reason(&self) -> Option<String>;
    /// Which embedder this is, `(backend, model)`: recorded beside the
    /// vectors it writes (`vec/meta`), so a store written by another
    /// model is found. `None` (the default): unnamed, nothing recorded.
    fn name(&self) -> Option<(String, String)> {
        None
    }
}

/// A deterministic fake for tests and probes: 64 dimensions, each word
/// (lowercased, split at anything not alphanumeric) counted into the
/// bucket its hash picks, so two texts sharing words are near. Costs
/// next to nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct HashEmbedder;

/// [`HashEmbedder`]'s dimension.
pub const HASH_DIM: usize = 64;

impl HashEmbedder {
    /// The vector for `text` (unit length).
    pub fn vector(text: &str) -> Vec<f32> {
        let mut v = vec![0f32; HASH_DIM];
        for w in text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
        {
            v[fnv(&w.to_lowercase()) as usize % HASH_DIM] += 1.0;
        }
        // Never the zero vector (its cosine is undefined).
        v[0] += 0.01;
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter_mut().for_each(|x| *x /= n);
        v
    }
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

impl Embedder for HashEmbedder {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(Self::vector(text))
    }
    fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(Self::vector(text))
    }
    fn is_resident(&self) -> bool {
        true
    }
    fn unavailable_reason(&self) -> Option<String> {
        None
    }
    fn name(&self) -> Option<(String, String)> {
        Some(("hash".into(), format!("hash-{HASH_DIM}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cos(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    #[test]
    fn shared_words_are_near_and_it_is_deterministic() {
        let a = HashEmbedder::vector("load the user record");
        let b = HashEmbedder::vector("load user");
        let c = HashEmbedder::vector("render a pipeline stage");
        assert_eq!(a, HashEmbedder::vector("load the user record"));
        assert!(cos(&a, &b) > cos(&a, &c));
        assert_eq!(HashEmbedder::vector("").len(), HASH_DIM);
    }
}
