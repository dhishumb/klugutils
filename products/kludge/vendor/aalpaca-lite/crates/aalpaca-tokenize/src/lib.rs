#![forbid(unsafe_code)]

//! First-party BPE tokenizer for the aalpaca inference engine.
//!
//! Two variants are supported:
//!
//! - **GPT-2-style byte-level BPE** (`tokenizer.ggml.model = "gpt2"`) — used
//!   by Llama 3.x, Qwen 2.5, GPT-2/3. See [`byte_bpe::GptBpe`].
//! - **Llama-style SentencePiece BPE** (`tokenizer.ggml.model = "llama"`) —
//!   used by Llama 1/2 and Mistral 7B. See [`spm_bpe::LlamaSp`].
//!
//! Public surface is intentionally compact:
//!
//! ```ignore
//! let gguf = aalpaca_gguf::GgufFile::open("model.gguf")?;
//! let tok = aalpaca_tokenize::Tokenizer::from_gguf(&gguf)?;
//! let ids = tok.encode("hello world");
//! let text = tok.decode(&ids);
//! ```
//!
//! See the limitations note on [`byte_bpe::GptBpe`] for the regex
//! pre-tokenization and special-token gaps in Phase 2 v1.

use aalpaca_gguf::GgufFile;
use thiserror::Error;

pub mod byte_bpe;
pub mod byte_map;
pub mod spm_bpe;
pub mod text_mark;
pub mod wordpiece;

pub use byte_bpe::{GptBpe, GptBpeSpec};
pub use spm_bpe::{LlamaSp, LlamaSpSpec};
pub use text_mark::{ControlStrings, TEXT_MARK};
pub use wordpiece::{Normalization as WordPieceNormalization, WordPiece};

#[derive(Debug, Error)]
pub enum LoadError {
    #[error("missing required metadata key: {0}")]
    MissingMetadata(&'static str),

    #[error("metadata key {key} has wrong type: expected {want}")]
    WrongMetadataType {
        key: &'static str,
        want: &'static str,
    },

    #[error("metadata array {key} element {index} has wrong type")]
    WrongArrayElementType { key: &'static str, index: usize },

    #[error("merge #{index} ({merge:?}): {reason}")]
    BadMerge {
        index: usize,
        merge: String,
        reason: &'static str,
    },

    #[error(
        "unsupported tokenizer model {0:?}; phase 2 v1 supports \"gpt2\" only \
         (llama/SentencePiece arrives later)"
    )]
    UnsupportedTokenizer(String),

    #[error("unsupported pre-tokenizer {which:?}: {reason}")]
    BadPreTokenizer { which: String, reason: String },
}

/// Identifies which BPE variant the GGUF declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenizerKind {
    /// GPT-2-style byte-level BPE. Used by Qwen 2.5, Llama 3.x, GPT-2/3.
    Gpt2,
    /// Llama-style SentencePiece BPE. Used by Llama 1/2, Mistral 7B.
    Llama,
    /// BERT WordPiece. Used by nomic-embed-text and BERT-family encoders.
    Bert,
}

/// The runtime tokenizer. Dispatches encode/decode to the underlying variant.
#[allow(clippy::large_enum_variant)] // one tokenizer per model; never stored in bulk
pub enum Tokenizer {
    Gpt2(GptBpe),
    Llama(LlamaSp),
    Bert(WordPiece),
}

impl Tokenizer {
    /// Load whichever variant the GGUF declares via `tokenizer.ggml.model`.
    pub fn from_gguf(gguf: &GgufFile) -> Result<Self, LoadError> {
        let model = gguf
            .metadata_str("tokenizer.ggml.model")
            .ok_or(LoadError::MissingMetadata("tokenizer.ggml.model"))?;
        match model {
            "gpt2" => Ok(Tokenizer::Gpt2(GptBpe::from_gguf(gguf)?)),
            "llama" => Ok(Tokenizer::Llama(LlamaSp::from_gguf(gguf)?)),
            "bert" => Ok(Tokenizer::Bert(WordPiece::from_gguf(gguf)?)),
            other => Err(LoadError::UnsupportedTokenizer(other.to_string())),
        }
    }

    /// Build directly from a [`GptBpeSpec`]. Convenient for tests and for
    /// embedding hosts that load their own vocab.
    pub fn gpt2_from_spec(spec: GptBpeSpec) -> Result<Self, LoadError> {
        Ok(Tokenizer::Gpt2(GptBpe::from_spec(spec)?))
    }

    /// Build directly from a [`LlamaSpSpec`].
    pub fn llama_from_spec(spec: LlamaSpSpec) -> Result<Self, LoadError> {
        Ok(Tokenizer::Llama(LlamaSp::from_spec(spec)?))
    }

    pub fn kind(&self) -> TokenizerKind {
        match self {
            Tokenizer::Gpt2(_) => TokenizerKind::Gpt2,
            Tokenizer::Llama(_) => TokenizerKind::Llama,
            Tokenizer::Bert(_) => TokenizerKind::Bert,
        }
    }

    pub fn vocab_size(&self) -> usize {
        match self {
            Tokenizer::Gpt2(t) => t.vocab_size(),
            Tokenizer::Llama(t) => t.vocab_size(),
            Tokenizer::Bert(t) => t.vocab_size(),
        }
    }

    /// Whether `id` is a CONTROL token (GGUF token type 3): a chat or
    /// turn marker such as `<|eot_id|>` or `<|start_header_id|>`, whose
    /// [`token_bytes`](Self::token_bytes) are its literal name rather
    /// than text. A constrained reply must not take one as content.
    /// USER_DEFINED tokens (Qwen's `<think>`) are text and answer false,
    /// as does every WordPiece id (that vocabulary has no types).
    pub fn is_control(&self, id: u32) -> bool {
        match self {
            Tokenizer::Gpt2(t) => t.is_control(id),
            Tokenizer::Llama(t) => t.is_control(id),
            Tokenizer::Bert(_) => false,
        }
    }

    /// The strings of the CONTROL tokens (chat and turn markers) the
    /// encoder would match in text, for [`text_mark::protect`]: message
    /// text marked with them encodes those strings as ordinary text.
    /// Empty for WordPiece.
    pub fn control_strings(&self) -> ControlStrings {
        match self {
            Tokenizer::Gpt2(t) => ControlStrings::new(t.control_strings()),
            Tokenizer::Llama(t) => ControlStrings::new(t.control_strings()),
            Tokenizer::Bert(_) => ControlStrings::default(),
        }
    }

    /// The token whose [`token_bytes`](Self::token_bytes) are exactly
    /// `[b]`, if the vocabulary has one. Byte-level BPE vocabularies have
    /// one for every byte, SentencePiece ones through byte fallback. A
    /// constrained reply uses this to know it can spell a closing
    /// sequence one byte per token. `None` for WordPiece (encoders do not
    /// generate).
    pub fn byte_token(&self, b: u8) -> Option<u32> {
        match self {
            Tokenizer::Gpt2(t) => t.byte_token(b),
            Tokenizer::Llama(t) => t.byte_token(b),
            Tokenizer::Bert(_) => None,
        }
    }

    pub fn bos_token_id(&self) -> Option<u32> {
        match self {
            Tokenizer::Gpt2(t) => t.bos_token_id(),
            Tokenizer::Llama(t) => t.bos_token_id(),
            Tokenizer::Bert(t) => Some(t.cls_token_id()),
        }
    }

    pub fn eos_token_id(&self) -> Option<u32> {
        match self {
            Tokenizer::Gpt2(t) => t.eos_token_id(),
            Tokenizer::Llama(t) => t.eos_token_id(),
            Tokenizer::Bert(t) => Some(t.sep_token_id()),
        }
    }

    /// Every token that ends a reply, sorted: the EOS, the GGUF's
    /// `tokenizer.ggml.eot_token_id` / `eom_token_id` when present, and
    /// the turn- and message-end markers llama.cpp recognises by name
    /// ([`END_OF_GENERATION_NAMES`]). Llama 3.1 declares `<|eot_id|>` as
    /// its EOS but also ends a turn with `<|eom_id|>`, and its GGUFs carry
    /// neither of the extra keys, so the names are what catch it. Empty
    /// for WordPiece (encoders do not generate).
    pub fn eog_token_ids(&self) -> &[u32] {
        match self {
            Tokenizer::Gpt2(t) => t.eog_token_ids(),
            Tokenizer::Llama(t) => t.eog_token_ids(),
            Tokenizer::Bert(_) => &[],
        }
    }

    /// Whether `id` ends a reply; see [`Self::eog_token_ids`].
    pub fn is_eog(&self, id: u32) -> bool {
        self.eog_token_ids().binary_search(&id).is_ok()
    }

    /// A decoder for a reply streamed token by token; see [`TextStream`].
    pub fn text_stream(&self) -> TextStream {
        TextStream {
            pending: Vec::new(),
            strip_leading_space: matches!(self, Tokenizer::Llama(t) if t.strips_leading_space()),
        }
    }

    pub fn bos_token(&self) -> Option<&str> {
        match self {
            Tokenizer::Gpt2(t) => t.bos_token(),
            Tokenizer::Llama(t) => t.bos_token(),
            Tokenizer::Bert(t) => t.token(t.cls_token_id()),
        }
    }

    pub fn eos_token(&self) -> Option<&str> {
        match self {
            Tokenizer::Gpt2(t) => t.eos_token(),
            Tokenizer::Llama(t) => t.eos_token(),
            Tokenizer::Bert(t) => t.token(t.sep_token_id()),
        }
    }

    pub fn chat_template(&self) -> Option<&str> {
        match self {
            Tokenizer::Gpt2(t) => t.chat_template(),
            Tokenizer::Llama(t) => t.chat_template(),
            Tokenizer::Bert(_) => None,
        }
    }

    /// Every special token's string in `text` becomes that token, except
    /// one right after a [`TEXT_MARK`], which is spelled in ordinary text
    /// tokens (the mark itself encodes to nothing); see [`text_mark`].
    ///
    /// The ids are a prompt, framed as llama.cpp frames one it tokenises
    /// with `add_special` (`/completion`, `llama-cli`): BOS first when the
    /// GGUF's `tokenizer.ggml.add_bos_token` says so (or, without the key,
    /// llama.cpp's default for the vocabulary), EOS last when
    /// `add_eos_token` does; see [`frame_prompt`] for the one place this
    /// differs (a text that already starts with BOS keeps one).
    pub fn encode(&self, text: &str) -> Vec<u32> {
        match self {
            Tokenizer::Gpt2(t) => t.encode(text),
            Tokenizer::Llama(t) => t.encode(text),
            Tokenizer::Bert(t) => t.encode(text),
        }
    }

    /// [`Self::encode`] without the BOS (and EOS) the vocabulary frames a
    /// prompt with: for text that continues a prompt rather than starting
    /// one (the text between two images).
    pub fn encode_no_bos(&self, text: &str) -> Vec<u32> {
        match self {
            Tokenizer::Gpt2(t) => t.encode_with(text, false),
            Tokenizer::Llama(t) => t.encode_with(text, false),
            Tokenizer::Bert(t) => t.encode(text),
        }
    }

    pub fn decode(&self, ids: &[u32]) -> String {
        match self {
            Tokenizer::Gpt2(t) => t.decode(ids),
            Tokenizer::Llama(t) => t.decode(ids),
            Tokenizer::Bert(t) => t.decode(ids),
        }
    }

    /// WordPiece only: how text is normalised before matching. See
    /// [`wordpiece::Normalization`]; `Ollama` reproduces Ollama's
    /// nomic-embed-text tokenization for consistency with a vector store
    /// it built.
    pub fn set_wordpiece_normalization(&mut self, mode: wordpiece::Normalization) {
        if let Tokenizer::Bert(t) = self {
            t.set_normalization(mode);
        }
    }

    /// The bytes a single token contributes to decoded text, which may
    /// be a partial UTF-8 character. Constrained decoding checks
    /// candidate tokens with this; BOS/EOS and unknown ids give nothing.
    /// A slice of the [`ByteTable`] built at load, so asking costs no
    /// allocation (the sampler may ask about many ids per token).
    pub fn token_bytes(&self, id: u32) -> &[u8] {
        match self {
            Tokenizer::Gpt2(t) => t.token_bytes(id),
            Tokenizer::Llama(t) => t.token_bytes(id),
            Tokenizer::Bert(t) => t
                .token(id)
                .map(|p| p.strip_prefix("##").unwrap_or(p).as_bytes())
                .unwrap_or_default(),
        }
    }

    /// Every token's bytes, as [`Self::token_bytes`] gives them, built
    /// once when the tokenizer was loaded. `None` for WordPiece, whose
    /// pieces are borrowed from the vocabulary as they are.
    pub fn byte_table(&self) -> Option<&ByteTable> {
        match self {
            Tokenizer::Gpt2(t) => Some(t.byte_table()),
            Tokenizer::Llama(t) => Some(t.byte_table()),
            Tokenizer::Bert(_) => None,
        }
    }
}

/// Frame a prompt's ids as llama.cpp does under `add_special`: `bos`
/// (when the vocabulary adds one) first and `eos` (likewise) last.
///
/// One difference, on purpose: a text that already starts with the BOS
/// token (a chat template that writes `<|begin_of_text|>` or `<bos>`, or a
/// raw prompt that spells it) is not given a second one, and one that
/// already ends with EOS is not given another. llama.cpp's tokenizer adds
/// both and warns ("the final prompt starts with 2 BOS tokens"); its chat
/// path strips the template's BOS before tokenising so a chat ends up with
/// one, which is what this gives every path.
pub fn frame_prompt(ids: &mut Vec<u32>, bos: Option<u32>, eos: Option<u32>) {
    if let Some(b) = bos {
        if ids.first() != Some(&b) {
            ids.insert(0, b);
        }
    }
    if let Some(e) = eos {
        if ids.last() != Some(&e) {
            ids.push(e);
        }
    }
}

/// The bytes of every token of a vocabulary, flattened into one buffer
/// with an end offset per id: built once at load from the per-token
/// decode, then read without allocating. Constrained decoding asks for a
/// candidate token's bytes once per candidate per step; decoding them
/// afresh each time (a hash lookup per character for byte-level BPE, and
/// an allocation) cost more than the check itself.
#[derive(Debug, Clone, Default)]
pub struct ByteTable {
    bytes: Vec<u8>,
    /// `ends[id]` is one past the last byte of `id`; `id`'s first byte is
    /// at `ends[id - 1]` (0 for id 0).
    ends: Vec<u32>,
}

impl ByteTable {
    /// The table of ids `0..n`, `decode(id, out)` appending each id's
    /// bytes to `out`.
    pub fn build(n: usize, mut decode: impl FnMut(u32, &mut Vec<u8>)) -> Self {
        let mut bytes = Vec::with_capacity(n * 6);
        let mut ends = Vec::with_capacity(n);
        for id in 0..n {
            decode(id as u32, &mut bytes);
            ends.push(u32::try_from(bytes.len()).expect("token bytes fit u32 offsets"));
        }
        bytes.shrink_to_fit();
        Self { bytes, ends }
    }

    /// The bytes of `id`; empty for an id outside the table.
    pub fn get(&self, id: u32) -> &[u8] {
        let i = id as usize;
        let Some(&end) = self.ends.get(i) else {
            return &[];
        };
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.bytes[start as usize..end as usize]
    }

    /// Number of ids in the table.
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }
}

/// Token names that end a reply whatever the GGUF's EOS is, as
/// llama.cpp's vocabulary loader lists them: turn ends (`<|eot_id|>`,
/// `<|im_end|>`, `<end_of_turn>`, `<|end|>`), Llama 3.1's end of message
/// before a tool call (`<|eom_id|>`), end-of-text markers, and the
/// harmony format's `<|return|>` / `<|call|>`.
pub const END_OF_GENERATION_NAMES: &[&str] = &[
    "<|eot_id|>",
    "<|eom_id|>",
    "<|im_end|>",
    "<|end|>",
    "<end_of_turn>",
    "<|endoftext|>",
    "<|end_of_text|>",
    "<EOT>",
    "_<EOT>",
    "<｜end▁of▁sentence｜>",
    "<|return|>",
    "<|call|>",
];

/// The sorted end-of-generation set of a vocabulary: `declared` ids (the
/// EOS and any EOT / EOM keys) plus every token named in
/// [`END_OF_GENERATION_NAMES`]. As in llama.cpp, a vocabulary with both
/// `<|return|>` and `<|call|>` (the harmony format) keeps `<|end|>` out:
/// there it ends one message of a turn, not the reply.
pub(crate) fn end_of_generation_ids(vocab: &[String], declared: &[Option<u32>]) -> Vec<u32> {
    let has = |name: &str| vocab.iter().any(|t| t == name);
    let harmony = has("<|return|>") && has("<|call|>");
    let mut ids: Vec<u32> = declared
        .iter()
        .flatten()
        .copied()
        .filter(|&id| (id as usize) < vocab.len())
        .collect();
    for (id, t) in vocab.iter().enumerate() {
        if END_OF_GENERATION_NAMES.contains(&t.as_str()) && !(harmony && t == "<|end|>") {
            ids.push(id as u32);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Decodes a reply as it is generated, one token at a time, into text
/// made only of whole characters.
///
/// Byte-level BPE splits a multi-byte character across tokens (é is
/// `C3` + `A9` in Llama 3's vocabulary), so decoding each token on its own
/// turns both halves into U+FFFD. This holds the bytes of an unfinished
/// character until the token that completes it arrives. The pieces it
/// returns, followed by [`finish`](Self::finish), concatenate to exactly
/// [`Tokenizer::decode`] of the same tokens: U+FFFD appears only for
/// bytes that are not UTF-8 however the reply continues, including a
/// character the reply ends in the middle of. For SentencePiece that
/// includes dropping the one leading space the decode drops, and not the
/// space before every later word, which decoding tokens one at a time
/// also lost.
///
/// Built by [`Tokenizer::text_stream`]; fed with
/// [`Tokenizer::token_bytes`]. Not meant for WordPiece, whose decode joins
/// pieces with spaces (encoders do not generate).
#[derive(Debug, Clone)]
pub struct TextStream {
    /// The start of a character whose remaining bytes have not arrived:
    /// at most three bytes.
    pending: Vec<u8>,
    /// Drop one leading space from the reply's first text, as
    /// [`Tokenizer::decode`] does for SentencePiece.
    strip_leading_space: bool,
}

impl TextStream {
    /// Add one token's bytes; returns the text they complete, which may
    /// be empty (the token ended mid-character) or carry characters held
    /// from earlier tokens.
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        let mut start = 0;
        while start < self.pending.len() {
            match std::str::from_utf8(&self.pending[start..]) {
                Ok(s) => {
                    out.push_str(s);
                    start = self.pending.len();
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    out.push_str(&String::from_utf8_lossy(
                        &self.pending[start..start + valid],
                    ));
                    start += valid;
                    match e.error_len() {
                        // Not UTF-8 whatever follows: one U+FFFD, as a
                        // lossy decode of the whole reply writes.
                        Some(n) => {
                            out.push(char::REPLACEMENT_CHARACTER);
                            start += n;
                        }
                        // A character still arriving.
                        None => break,
                    }
                }
            }
        }
        self.pending.drain(..start);
        self.strip(out)
    }

    /// The reply is over: whatever is still held is a character cut off
    /// mid-way, and becomes U+FFFD.
    pub fn finish(&mut self) -> String {
        let rest = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        self.strip(rest)
    }

    fn strip(&mut self, s: String) -> String {
        if !self.strip_leading_space || s.is_empty() {
            return s;
        }
        self.strip_leading_space = false;
        match s.strip_prefix(' ') {
            Some(rest) => rest.to_string(),
            None => s,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// Llama 3.1's GGUF declares only `<|eot_id|>` as EOS; `<|eom_id|>`
    /// and `<|end_of_text|>` end a reply by name.
    #[test]
    fn the_end_set_adds_named_markers_to_the_declared_ids() {
        let vocab = names(&["a", "<|end_of_text|>", "<|eom_id|>", "<|eot_id|>", "b"]);
        assert_eq!(end_of_generation_ids(&vocab, &[Some(3)]), vec![1, 2, 3]);
        // A declared id need not have a known name, and is not repeated.
        assert_eq!(
            end_of_generation_ids(&vocab, &[Some(4), Some(3), None]),
            vec![1, 2, 3, 4]
        );
        // Out-of-range declarations are ignored.
        assert_eq!(end_of_generation_ids(&vocab, &[Some(99)]), vec![1, 2, 3]);
        // Nothing to end on.
        assert!(end_of_generation_ids(&names(&["a", "b"]), &[None]).is_empty());
    }

    /// In the harmony format `<|end|>` closes one message of a turn;
    /// elsewhere (Phi-3) it ends the reply.
    #[test]
    fn harmony_keeps_end_out_of_the_set() {
        let phi = names(&["<|end|>", "x"]);
        assert_eq!(end_of_generation_ids(&phi, &[]), vec![0]);
        let harmony = names(&["<|end|>", "<|return|>", "<|call|>"]);
        assert_eq!(end_of_generation_ids(&harmony, &[]), vec![1, 2]);
    }

    fn stream_all(chunks: &[&[u8]], strip: bool) -> (Vec<String>, String) {
        let mut s = TextStream {
            pending: Vec::new(),
            strip_leading_space: strip,
        };
        let pieces: Vec<String> = chunks.iter().map(|c| s.push(c)).collect();
        let tail = s.finish();
        (pieces, tail)
    }

    #[test]
    fn a_split_character_is_held_until_it_completes() {
        let (pieces, tail) = stream_all(
            &[
                b"caf",
                b"\xC3",
                b"\xA9 ",
                b"\xF0",
                b"\x9F\x98",
                b"\x80",
                b"!",
            ],
            false,
        );
        assert_eq!(pieces, vec!["caf", "", "é ", "", "", "😀", "!"]);
        assert_eq!(tail, "");
    }

    /// Bytes that are not UTF-8 however the reply goes on are U+FFFD at
    /// once; a character cut off by the end of the reply is U+FFFD at the
    /// end.
    #[test]
    fn only_truly_invalid_bytes_become_replacement_characters() {
        let (pieces, tail) = stream_all(&[b"a\x80b", b"\xC3", b"(", b"\xE2\x82"], false);
        assert_eq!(pieces, vec!["a\u{FFFD}b", "", "\u{FFFD}(", ""]);
        assert_eq!(tail, "\u{FFFD}");
    }

    #[test]
    fn sentencepiece_drops_one_leading_space_only() {
        let (pieces, tail) = stream_all(&[b"", b" Hello", b" world"], true);
        assert_eq!(pieces, vec!["", "Hello", " world"]);
        assert_eq!(tail, "");
        // The strip waits for the first text, even behind a split char.
        let (pieces, _) = stream_all(&[b"\xC3", b"\xA9 x"], true);
        assert_eq!(pieces, vec!["", "é x"]);
    }

    /// The stream's pieces concatenate to a lossy decode of the whole,
    /// however the bytes are cut: every split of a buffer mixing ASCII,
    /// two-, three- and four-byte characters, and invalid bytes.
    #[test]
    fn the_stream_concatenates_to_the_lossy_decode_under_any_split() {
        let whole: &[u8] = b"a\xC3\xA9\xE2\x82\xAC\xF0\x9F\x98\x80\x80\xC3(\xF0\x9F\xE2";
        let expected = String::from_utf8_lossy(whole).into_owned();
        // Every way to cut it into three pieces.
        for i in 0..=whole.len() {
            for j in i..=whole.len() {
                let (pieces, tail) = stream_all(&[&whole[..i], &whole[i..j], &whole[j..]], false);
                assert_eq!(pieces.concat() + &tail, expected, "cut at {i}, {j}");
            }
        }
        // And one byte at a time.
        let bytes: Vec<&[u8]> = whole.chunks(1).collect();
        let (pieces, tail) = stream_all(&bytes, false);
        assert_eq!(pieces.concat() + &tail, expected);
    }
}
