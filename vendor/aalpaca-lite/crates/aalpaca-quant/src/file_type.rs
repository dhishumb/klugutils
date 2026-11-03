//! The quantisation names a GGUF file is published under, and which of
//! them this engine decodes.
//!
//! A GGUF's `general.file_type` is llama.cpp's `llama_ftype`: one number
//! for the recipe the quantiser followed (`Q4_K_M` = 15 stores most
//! weights as Q4_K and the sensitive ones as Q6_K). Publishers put the
//! same name in the file name (`Llama-3.2-1B-Instruct-Q8_0.gguf`) and in
//! Ollama tags (`1b-instruct-q8_0`). [`QUANTS`] is the table both are
//! read with; [`Quant::decoded`] says whether every tensor kind the
//! recipe writes has a decoder in this crate ([`decodes`], the same match
//! as [`crate::dequantize`]).

use aalpaca_gguf::TensorKind;

/// One row of the `llama_ftype` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Quant {
    /// The canonical spelling, as llama.cpp's quantiser names it.
    pub name: &'static str,
    /// `general.file_type`.
    pub file_type: u32,
    /// The tensor kinds the recipe writes for weight matrices (norms and
    /// biases stay F32 in every recipe). Empty for the kinds the GGUF
    /// parser does not know (the IQ and ternary families).
    pub kinds: &'static [TensorKind],
}

use TensorKind as K;

/// Every `llama_ftype` value llama.cpp still writes.
pub const QUANTS: &[Quant] = &[
    q("F32", 0, &[K::F32]),
    q("F16", 1, &[K::F16]),
    q("Q4_0", 2, &[K::Q4_0, K::Q6_K]),
    q("Q4_1", 3, &[K::Q4_1, K::Q6_K]),
    q("Q8_0", 7, &[K::Q8_0]),
    q("Q5_0", 8, &[K::Q5_0, K::Q6_K]),
    q("Q5_1", 9, &[K::Q5_1, K::Q6_K]),
    q("Q2_K", 10, &[K::Q2_K, K::Q3_K, K::Q4_K, K::Q6_K]),
    q("Q3_K_S", 11, &[K::Q3_K, K::Q6_K]),
    q("Q3_K_M", 12, &[K::Q3_K, K::Q4_K, K::Q5_K, K::Q6_K]),
    q("Q3_K_L", 13, &[K::Q3_K, K::Q5_K, K::Q6_K]),
    q("Q4_K_S", 14, &[K::Q4_K, K::Q5_K, K::Q6_K]),
    q("Q4_K_M", 15, &[K::Q4_K, K::Q6_K]),
    q("Q5_K_S", 16, &[K::Q5_K, K::Q6_K]),
    q("Q5_K_M", 17, &[K::Q5_K, K::Q6_K]),
    q("Q6_K", 18, &[K::Q6_K]),
    q("IQ2_XXS", 19, &[]),
    q("IQ2_XS", 20, &[]),
    q("Q2_K_S", 21, &[K::Q2_K, K::Q4_K, K::Q6_K]),
    q("IQ3_XS", 22, &[]),
    q("IQ3_XXS", 23, &[]),
    q("IQ1_S", 24, &[]),
    q("IQ4_NL", 25, &[]),
    q("IQ3_S", 26, &[]),
    q("IQ3_M", 27, &[]),
    q("IQ2_S", 28, &[]),
    q("IQ2_M", 29, &[]),
    q("IQ4_XS", 30, &[]),
    q("IQ1_M", 31, &[]),
    q("BF16", 32, &[K::BF16]),
    q("TQ1_0", 36, &[]),
    q("TQ2_0", 37, &[]),
    q("MXFP4_MOE", 38, &[]),
];

const fn q(name: &'static str, file_type: u32, kinds: &'static [TensorKind]) -> Quant {
    Quant {
        name,
        file_type,
        kinds,
    }
}

/// Whether [`crate::dequantize`] (and so every matmul path) decodes
/// tensors of `kind`.
pub fn decodes(kind: TensorKind) -> bool {
    matches!(
        kind,
        K::F32 | K::F16 | K::Q3_K | K::Q4_K | K::Q5_K | K::Q6_K | K::Q8_0
    )
}

impl Quant {
    /// The row named `name`, ignoring case (`q4_k_m` is Q4_K_M).
    pub fn from_name(name: &str) -> Option<Quant> {
        QUANTS
            .iter()
            .copied()
            .find(|q| q.name.eq_ignore_ascii_case(name))
    }

    /// The row for a `general.file_type` value.
    pub fn from_file_type(file_type: u32) -> Option<Quant> {
        QUANTS.iter().copied().find(|q| q.file_type == file_type)
    }

    /// The quant a file name or tag spells, as a whole word between `-`,
    /// `.` or `_` separators (`Llama-3.2-1B-Instruct-Q4_K_M.gguf`,
    /// `qwen3-30b-a3b-q8_0`, `model.Q6_K.gguf`). The longest name wins,
    /// so `Q4_K_M` is not read as `Q4_K_S` or cut short; a name the table
    /// does not have (`Q4_K_L`, a publisher's own mix) is `None`.
    pub fn from_filename(file: &str) -> Option<Quant> {
        let upper = file.to_ascii_uppercase();
        let sep = |c: Option<char>| c.is_none_or(|c| matches!(c, '-' | '.' | '_'));
        let mut best: Option<Quant> = None;
        for q in QUANTS {
            if best.is_some_and(|b| b.name.len() >= q.name.len()) {
                continue;
            }
            let found = upper.match_indices(q.name).any(|(at, m)| {
                sep(upper[..at].chars().next_back()) && sep(upper[at + m.len()..].chars().next())
            });
            if found {
                best = Some(*q);
            }
        }
        best
    }

    /// Every tensor kind the recipe writes has a decoder here.
    pub fn decoded(&self) -> bool {
        !self.kinds.is_empty() && self.kinds.iter().all(|k| decodes(*k))
    }
}

impl std::fmt::Display for Quant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_is_the_dequantize_match() {
        let all = [
            K::F32,
            K::F16,
            K::Q4_0,
            K::Q4_1,
            K::Q5_0,
            K::Q5_1,
            K::Q8_0,
            K::Q8_1,
            K::Q2_K,
            K::Q3_K,
            K::Q4_K,
            K::Q5_K,
            K::Q6_K,
            K::Q8_K,
            K::I8,
            K::I16,
            K::I32,
            K::I64,
            K::F64,
            K::BF16,
        ];
        for kind in all {
            let (block, bytes) = kind.block_layout();
            let src = vec![0u8; bytes as usize];
            let mut dst = vec![0f32; block as usize];
            let works = crate::dequantize(kind, &src, &mut dst).is_ok();
            assert_eq!(decodes(kind), works, "{kind:?}");
        }
    }

    #[test]
    fn names_ids_and_file_names_resolve() {
        assert_eq!(Quant::from_name("q4_k_m").unwrap().file_type, 15);
        assert_eq!(Quant::from_file_type(7).unwrap().name, "Q8_0");
        let f = |s: &str| Quant::from_filename(s).map(|q| q.name);
        assert_eq!(f("Llama-3.2-1B-Instruct-Q4_K_M.gguf"), Some("Q4_K_M"));
        assert_eq!(f("Llama-3.2-1B-Instruct-Q8_0.gguf"), Some("Q8_0"));
        assert_eq!(f("qwen3-30b-a3b-q8_0"), Some("Q8_0"));
        assert_eq!(f("1b-instruct-q6_K"), Some("Q6_K"));
        assert_eq!(f("model.Q5_K_S.gguf"), Some("Q5_K_S"));
        assert_eq!(f("Llama-3.2-1B-Instruct-IQ4_XS.gguf"), Some("IQ4_XS"));
        assert_eq!(f("Llama-3.2-1B-Instruct-f16.gguf"), Some("F16"));
        // A publisher's own mix is not guessed at.
        assert_eq!(f("Llama-3.2-1B-Instruct-Q4_K_L.gguf"), None);
        // No word boundary, no match: "BQ8_0X" is not Q8_0.
        assert_eq!(f("BQ8_0X.gguf"), None);
        assert_eq!(f("30b-a3b"), None);
    }

    #[test]
    fn only_recipes_with_every_kind_decoded_are_decoded() {
        let d = |n: &str| Quant::from_name(n).unwrap().decoded();
        for n in ["F32", "F16", "Q8_0", "Q6_K", "Q5_K_M", "Q4_K_M", "Q3_K_M"] {
            assert!(d(n), "{n}");
        }
        for n in ["Q4_0", "Q2_K", "IQ4_XS", "BF16", "MXFP4_MOE"] {
            assert!(!d(n), "{n}");
        }
    }
}
