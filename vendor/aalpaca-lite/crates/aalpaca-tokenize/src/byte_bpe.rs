//! GPT-2-style byte-level BPE encoder/decoder.
//!
//! The encode path:
//! 1. Walk the input one byte position at a time, peeling off any special
//!    token (e.g. `<|begin_of_text|>`) whose registered string starts there.
//!    Special-token matches are longest-wins.
//! 2. For each run of normal (non-special) text:
//!    - If a pre-tokenization splitter is configured (e.g. `llama-bpe`),
//!      slice the run into pieces via the canonical regex.
//!    - UTF-8 encode each piece, map each byte through the
//!      [`byte_map::byte_encoder`] bijection so the BPE vocabulary deals
//!      only with printable characters, look up the initial single-char
//!      token ids, and greedily apply the merge with the lowest priority
//!      number (= highest training priority) until no adjacent pair can be
//!      merged.
//! 3. Emit the special-token id between adjacent text runs.
//!
//! Decoding is the reverse: token id → token string → chars → bytes → UTF-8.
//! Special-token vocab entries whose chars aren't in the byte map round-trip
//! as their literal string (e.g. `<|begin_of_text|>`).
//!
//! Remaining limitations:
//! - The greedy BPE inner loop is O(n²) in piece length; acceptable for
//!   chat-scale inputs (the pre-tokenizer keeps pieces short), will be
//!   replaced by a heap-based merge for long contexts.

use std::collections::HashMap;

use aalpaca_gguf::GgufFile;
use regex::Regex;

use crate::LoadError;
use crate::byte_map;

/// GGUF metadata `tokenizer.ggml.token_type` value for CONTROL/special tokens.
const TOKEN_TYPE_CONTROL: i32 = 3;

/// `tokenizer.ggml.token_type` value for USER_DEFINED — the "added tokens"
/// a model card declares outside the BPE vocabulary. Qwen 3 registers
/// `<think>`, `</think>`, `<tool_call>` and friends this way rather than as
/// CONTROL. They are still matched atomically before BPE runs (this is what
/// the reference tokenizer does); missing that splits `<think>` into
/// `<th` + `ink` + `>` , which is not what the model was trained on.
const TOKEN_TYPE_USER_DEFINED: i32 = 4;

/// Pre-tokenizer mode. `None` means "no pre-split — BPE merges across the
/// whole text run." `LlamaBpe` runs the canonical llama-bpe regex (or
/// one of its siblings); its flag says whether that pattern has the
/// `\s*[\r\n]` line-break alternative (see [`pre_split`]).
enum PreSplitter {
    None,
    LlamaBpe(Regex, bool),
}

/// The canonical llama-bpe pre-tokenization regex, adapted to the Rust
/// `regex` crate's syntax: ggml's possessive quantifiers `?+` and `++` are
/// rewritten as plain `?` and `+`, and the negative-lookahead alternative
/// `\s+(?!\S)`, which the crate cannot express, is dropped here and
/// emulated by [`pre_split`]: a run of two or more whitespace characters
/// followed by a non-space gives its last character to the next piece
/// (`"a  <b"` splits `a` / ` ` / ` <` / `b`, as llama.cpp does).
const LLAMA_BPE_REGEX: &str = r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}{1,3}| ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]|\s+";

/// ggml's `qwen2` pre-tokenizer (Qwen 2.5 / Qwen 3), same adaptation as
/// above. Differs from llama-bpe in splitting digits one at a time.
const QWEN2_REGEX: &str = r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}| ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+";

/// Mistral's `tekken` pre-tokenizer (Devstral Small 2, Ministral 3),
/// from the model's `tokenizer.json`, which llama.cpp quotes as the
/// original of its `LLAMA_VOCAB_PRE_TYPE_TEKKEN` expression
/// (`src/llama-vocab.cpp` line 426 at `a37cc46`; its line 428 rewrites
/// the Unicode letter classes as lookaheads for ggml's own regex
/// engine, which the `regex` crate does not need). Same adaptation as
/// above for `\s+(?!\S)`. It has no contraction alternative, splits
/// digits one at a time, splits a word before an upper-case run that
/// follows lower case (`CamelCase` -> `Camel` `Case`), and lets a
/// punctuation run swallow trailing `/`.
const TEKKEN_REGEX: &str = r"[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]*[\p{Ll}\p{Lm}\p{Lo}\p{M}]+|[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]+[\p{Ll}\p{Lm}\p{Lo}\p{M}]*|\p{N}| ?[^\s\p{L}\p{N}]+[\r\n/]*|\s*[\r\n]+|\s+";

/// ggml's `default` pre-tokenizer: the original GPT-2 regex, same
/// adaptation (Mistral-family GPT-2-style vocabs declare it).
const GPT2_DEFAULT_REGEX: &str =
    r"'s|'t|'re|'ve|'m|'ll|'d| ?\p{L}+| ?\p{N}+| ?[^\s\p{L}\p{N}]+|\s+";

/// llama.cpp's `add_bos` for a BPE vocabulary whose GGUF does not say
/// (`llama_vocab::impl::load`): on for the Llama 3 family of
/// pre-tokenizers and a few others, off for the rest (Qwen among them).
fn pre_adds_bos(pre: Option<&str>) -> bool {
    matches!(
        pre,
        Some(
            "llama3"
                | "llama-v3"
                | "llama-bpe"
                | "falcon3"
                | "falcon-h1"
                | "midm-2.0"
                | "jina-v5-nano"
                | "lfm2"
                | "tekken"
                | "pixtral"
                | "chameleon"
                | "nemotron-3.5-embed"
        )
    )
}

/// A loaded GPT-2-style byte-level BPE tokenizer.
pub struct GptBpe {
    vocab: Vec<String>,
    vocab_to_id: HashMap<String, u32>,
    /// `(left_id, right_id) -> (priority, merged_id)`. Lower priority wins.
    merges: HashMap<(u32, u32), (u32, u32)>,
    byte_encoder: [char; 256],
    byte_decoder: HashMap<char, u8>,
    bos_token_id: Option<u32>,
    eos_token_id: Option<u32>,
    /// String form of `bos_token_id` (vocab lookup), if any.
    bos_token: Option<String>,
    /// String form of `eos_token_id` (vocab lookup), if any.
    eos_token: Option<String>,
    /// Map from a special-token literal string (e.g. `"<|begin_of_text|>"`)
    /// to its vocab id. Built from `tokenizer.ggml.token_type == 3`.
    special_tokens: HashMap<String, u32>,
    /// Special-token strings ordered by length descending, for greedy
    /// longest-match scanning during encode().
    specials_by_len: Vec<String>,
    /// Per-id: the token is CONTROL (`<|eot_id|>`, `<|start_header_id|>`
    /// and the like) — structure, not text the model writes.
    control: Vec<bool>,
    /// Sorted ids that end a reply; see [`crate::Tokenizer::eog_token_ids`].
    eog: Vec<u32>,
    /// Optional regex pre-tokenizer.
    pre_splitter: PreSplitter,
    /// A piece that is itself a vocabulary entry is emitted as that
    /// token without running the merges (Hugging Face's BPE
    /// `ignore_merges`; llama.cpp sets it for `tekken`). The merges can
    /// reach a different split for such a piece.
    ignore_merges: bool,
    /// Optional Jinja chat template (raw string from GGUF metadata).
    chat_template: Option<String>,
    /// A prompt starts with BOS ([`crate::frame_prompt`]): the GGUF's
    /// `tokenizer.ggml.add_bos_token`, or llama.cpp's default for the
    /// pre-tokenizer when the key is absent. Off when built from a spec.
    add_bos: bool,
    /// A prompt ends with EOS: `tokenizer.ggml.add_eos_token` (default off).
    add_eos: bool,
    /// Every token's bytes, built once from [`Self::token_bytes_uncached`].
    table: crate::ByteTable,
}

/// Inputs needed to construct a [`GptBpe`] from in-memory data. Used by tests
/// and other non-GGUF construction paths.
#[derive(Debug, Clone, Default)]
pub struct GptBpeSpec {
    pub tokens: Vec<String>,
    /// Each entry is `"LEFT_TOKEN RIGHT_TOKEN"` separated by a single space.
    pub merges: Vec<String>,
    pub bos_token_id: Option<u32>,
    pub eos_token_id: Option<u32>,
    /// Per-token type id, as found in `tokenizer.ggml.token_type`. Length must
    /// match `tokens` (when non-empty). Value `3` means CONTROL/special; those
    /// entries become special-token-aware matches during encode().
    /// If empty, no special-token handling is performed.
    pub token_types: Vec<i32>,
    /// Pre-tokenization mode string (`tokenizer.ggml.pre`). Understood:
    /// `"llama-bpe"`, `"qwen2"`, `"tekken"` or `"default"`; anything else falls back to whole-segment BPE with a
    /// `tracing::warn!`.
    pub pre: Option<String>,
    /// Raw Jinja chat template string, when available.
    pub chat_template: Option<String>,
}

impl GptBpe {
    pub fn from_spec(spec: GptBpeSpec) -> Result<Self, LoadError> {
        let GptBpeSpec {
            tokens,
            merges: merge_strings,
            bos_token_id,
            eos_token_id,
            token_types,
            pre,
            chat_template,
        } = spec;

        if !token_types.is_empty() && token_types.len() != tokens.len() {
            return Err(LoadError::WrongMetadataType {
                key: "tokenizer.ggml.token_type",
                want: "array with same length as tokenizer.ggml.tokens",
            });
        }

        let mut vocab_to_id = HashMap::with_capacity(tokens.len());
        for (i, t) in tokens.iter().enumerate() {
            // Vocab dupes shouldn't happen, but if they do, first one wins.
            vocab_to_id.entry(t.clone()).or_insert(i as u32);
        }

        let mut merges = HashMap::with_capacity(merge_strings.len());
        for (i, m) in merge_strings.iter().enumerate() {
            // Format is "LEFT RIGHT" — split on the *last* space to be robust
            // to tokens that contain a leading space (eg. "Ġfoo"), although
            // GPT-2 merges never have spaces inside a token.
            let mut parts = m.splitn(2, ' ');
            let left = parts.next().ok_or_else(|| LoadError::BadMerge {
                index: i,
                merge: m.clone(),
                reason: "missing left token",
            })?;
            let right = parts.next().ok_or_else(|| LoadError::BadMerge {
                index: i,
                merge: m.clone(),
                reason: "missing right token",
            })?;
            let left_id = *vocab_to_id.get(left).ok_or_else(|| LoadError::BadMerge {
                index: i,
                merge: m.clone(),
                reason: "left token not in vocab",
            })?;
            let right_id = *vocab_to_id.get(right).ok_or_else(|| LoadError::BadMerge {
                index: i,
                merge: m.clone(),
                reason: "right token not in vocab",
            })?;
            let merged_str = format!("{left}{right}");
            let merged_id = *vocab_to_id
                .get(&merged_str)
                .ok_or_else(|| LoadError::BadMerge {
                    index: i,
                    merge: m.clone(),
                    reason: "merged token not in vocab",
                })?;
            merges.insert((left_id, right_id), (i as u32, merged_id));
        }

        // Build the special-token map from any token whose type is CONTROL (3)
        // or USER_DEFINED (4). Both are matched atomically before BPE; UNUSED
        // (5) padding entries are deliberately left out.
        let mut special_tokens: HashMap<String, u32> = HashMap::new();
        for (i, t) in tokens.iter().enumerate() {
            let ty = token_types.get(i).copied();
            if ty == Some(TOKEN_TYPE_CONTROL) || ty == Some(TOKEN_TYPE_USER_DEFINED) {
                special_tokens.insert(t.clone(), i as u32);
            }
        }
        let control: Vec<bool> = (0..tokens.len())
            .map(|i| token_types.get(i) == Some(&TOKEN_TYPE_CONTROL))
            .collect();
        let mut specials_by_len: Vec<String> = special_tokens.keys().cloned().collect();
        // Longest-match-wins during scan.
        specials_by_len.sort_by_key(|s| std::cmp::Reverse(s.len()));

        let ignore_merges = pre.as_deref() == Some("tekken");
        let pre_splitter = match pre.as_deref() {
            None => PreSplitter::None,
            Some(which @ ("llama-bpe" | "qwen2" | "tekken" | "default")) => {
                let pattern = match which {
                    "llama-bpe" => LLAMA_BPE_REGEX,
                    "qwen2" => QWEN2_REGEX,
                    "tekken" => TEKKEN_REGEX,
                    _ => GPT2_DEFAULT_REGEX,
                };
                let re = Regex::new(pattern).map_err(|e| LoadError::BadPreTokenizer {
                    which: which.to_string(),
                    reason: e.to_string(),
                })?;
                PreSplitter::LlamaBpe(re, which != "default")
            }
            Some(other) => {
                tracing::warn!(
                    pre = other,
                    "unrecognized tokenizer.ggml.pre value; falling back to whole-segment BPE"
                );
                PreSplitter::None
            }
        };

        let byte_encoder = byte_map::byte_encoder();
        let byte_decoder = byte_map::byte_decoder(&byte_encoder);

        // Look up the *string* forms of BOS / EOS so the Jinja template can
        // splice them in directly.
        let lookup_str = |id: Option<u32>| -> Option<String> {
            id.and_then(|i| tokens.get(i as usize).cloned())
        };
        let bos_token = lookup_str(bos_token_id);
        let eos_token = lookup_str(eos_token_id);
        let eog = crate::end_of_generation_ids(&tokens, &[eos_token_id]);

        let mut t = Self {
            vocab: tokens,
            vocab_to_id,
            merges,
            byte_encoder,
            byte_decoder,
            bos_token_id,
            eos_token_id,
            bos_token,
            eos_token,
            special_tokens,
            specials_by_len,
            control,
            eog,
            pre_splitter,
            ignore_merges,
            chat_template,
            add_bos: false,
            add_eos: false,
            table: crate::ByteTable::default(),
        };
        t.table = crate::ByteTable::build(t.vocab.len(), |id, out| t.push_token_bytes(id, out));
        Ok(t)
    }

    pub fn from_gguf(gguf: &GgufFile) -> Result<Self, LoadError> {
        let tokens_val = gguf
            .metadata("tokenizer.ggml.tokens")
            .ok_or(LoadError::MissingMetadata("tokenizer.ggml.tokens"))?;
        let tokens = helpers::string_array(tokens_val, "tokenizer.ggml.tokens")?;

        let merges_val = gguf
            .metadata("tokenizer.ggml.merges")
            .ok_or(LoadError::MissingMetadata("tokenizer.ggml.merges"))?;
        let merges = helpers::string_array(merges_val, "tokenizer.ggml.merges")?;

        let bos_token_id = gguf.metadata_u32("tokenizer.ggml.bos_token_id");
        let eos_token_id = gguf.metadata_u32("tokenizer.ggml.eos_token_id");

        // Optional `tokenizer.ggml.token_type` — array of i32. Missing for
        // older models; absent → no special tokens are recognized.
        let token_types = match gguf.metadata("tokenizer.ggml.token_type") {
            Some(v) => helpers::i32_array(v, "tokenizer.ggml.token_type")?,
            None => Vec::new(),
        };

        let pre = gguf.metadata_str("tokenizer.ggml.pre").map(str::to_string);
        let add_bos = gguf
            .metadata_bool("tokenizer.ggml.add_bos_token")
            .unwrap_or_else(|| pre_adds_bos(pre.as_deref()));
        let add_eos = gguf
            .metadata_bool("tokenizer.ggml.add_eos_token")
            .unwrap_or(false);
        if pre.is_none() {
            tracing::warn!(
                "tokenizer.ggml.pre missing; using whole-segment BPE (output may diverge \
                 from reference on inputs that pre-tokenization would have split)"
            );
        }

        let chat_template = gguf
            .metadata_str("tokenizer.chat_template")
            .map(str::to_string);

        let eot = gguf.metadata_u32("tokenizer.ggml.eot_token_id");
        let eom = gguf.metadata_u32("tokenizer.ggml.eom_token_id");
        let mut t = Self::from_spec(GptBpeSpec {
            tokens,
            merges,
            bos_token_id,
            eos_token_id,
            token_types,
            pre,
            chat_template,
        })?;
        t.eog = crate::end_of_generation_ids(&t.vocab, &[eos_token_id, eot, eom]);
        t.add_bos = add_bos;
        t.add_eos = add_eos;
        Ok(t)
    }

    /// Set whether a prompt is framed with BOS and EOS (what
    /// `tokenizer.ggml.add_bos_token` / `add_eos_token` say in a GGUF);
    /// for tokenizers built from a [`GptBpeSpec`].
    pub fn with_framing(mut self, add_bos: bool, add_eos: bool) -> Self {
        self.add_bos = add_bos;
        self.add_eos = add_eos;
        self
    }

    /// Whether a prompt starts with BOS ([`Self::encode`]).
    pub fn add_bos(&self) -> bool {
        self.add_bos
    }

    /// Whether a prompt ends with EOS ([`Self::encode`]).
    pub fn add_eos(&self) -> bool {
        self.add_eos
    }

    pub fn vocab_size(&self) -> usize {
        self.vocab.len()
    }

    /// Whether `id` is a CONTROL token (GGUF token type 3).
    pub fn is_control(&self, id: u32) -> bool {
        self.control.get(id as usize).copied().unwrap_or(false)
    }

    /// The strings of the CONTROL tokens the encoder matches (in no
    /// particular order).
    pub fn control_strings(&self) -> Vec<String> {
        self.special_tokens
            .iter()
            .filter(|(_, id)| self.is_control(**id))
            .map(|(s, _)| s.clone())
            .collect()
    }

    /// The token that decodes to exactly the byte `b`, if the vocabulary
    /// has one (a byte-level vocabulary has all 256).
    pub fn byte_token(&self, b: u8) -> Option<u32> {
        let id = *self
            .vocab_to_id
            .get(&self.byte_encoder[b as usize].to_string())?;
        (!self.is_control(id)).then_some(id)
    }

    pub fn bos_token_id(&self) -> Option<u32> {
        self.bos_token_id
    }

    pub fn eos_token_id(&self) -> Option<u32> {
        self.eos_token_id
    }

    /// Sorted ids that end a reply; see [`crate::Tokenizer::eog_token_ids`].
    pub fn eog_token_ids(&self) -> &[u32] {
        &self.eog
    }

    pub fn bos_token(&self) -> Option<&str> {
        self.bos_token.as_deref()
    }

    pub fn eos_token(&self) -> Option<&str> {
        self.eos_token.as_deref()
    }

    pub fn chat_template(&self) -> Option<&str> {
        self.chat_template.as_deref()
    }

    /// A prompt's ids, framed as llama.cpp frames a prompt it tokenises
    /// with `add_special`: BOS first when [`Self::add_bos`], EOS last when
    /// [`Self::add_eos`], each only when the text did not already supply
    /// it ([`crate::frame_prompt`]).
    pub fn encode(&self, text: &str) -> Vec<u32> {
        self.encode_with(text, true)
    }

    /// [`Self::encode`] with the framing decided by the caller: `false`
    /// for text that continues a prompt (the text after an image), which
    /// takes neither BOS nor EOS.
    pub fn encode_with(&self, text: &str, add_special: bool) -> Vec<u32> {
        let mut out = self.encode_text(text);
        if add_special {
            crate::frame_prompt(
                &mut out,
                self.bos_token_id.filter(|_| self.add_bos),
                self.eos_token_id.filter(|_| self.add_eos),
            );
        }
        out
    }

    /// The text's ids, unframed.
    fn encode_text(&self, text: &str) -> Vec<u32> {
        // Walk `text` byte-by-byte, splitting on any registered special-token
        // match (longest-wins, scanned per `specials_by_len`). The intervening
        // runs of "normal" text are accumulated into a byte buffer and flushed
        // through the regular BPE path at every special-token boundary and at
        // end-of-input.
        let bytes = text.as_bytes();
        let mut out: Vec<u32> = Vec::new();
        let mut buf: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            // A special's string behind a text mark is message text: it
            // joins the run as ordinary bytes and the mark is dropped
            // (see [`crate::text_mark`]).
            if let Some(r) = crate::text_mark::marked_special(&bytes[i..], |at| {
                self.match_special_at(text, i + at).map(|(_, len)| len)
            }) {
                buf.extend_from_slice(&bytes[i + r.start..i + r.end]);
                i += r.end;
                continue;
            }
            if let Some((special_id, special_len)) = self.match_special_at(text, i) {
                if !buf.is_empty() {
                    let chunk = std::str::from_utf8(&buf).unwrap_or("");
                    self.encode_segment_into(chunk, &mut out);
                    buf.clear();
                }
                out.push(special_id);
                i += special_len;
            } else {
                buf.push(bytes[i]);
                i += 1;
            }
        }
        if !buf.is_empty() {
            let chunk = std::str::from_utf8(&buf).unwrap_or("");
            self.encode_segment_into(chunk, &mut out);
        }
        out
    }

    /// Returns `(id, byte_length)` if a special token starts at `byte_off`.
    fn match_special_at(&self, text: &str, byte_off: usize) -> Option<(u32, usize)> {
        if self.special_tokens.is_empty() {
            return None;
        }
        let remainder = &text.as_bytes()[byte_off..];
        for s in &self.specials_by_len {
            let sb = s.as_bytes();
            if remainder.len() >= sb.len() && &remainder[..sb.len()] == sb {
                if let Some(&id) = self.special_tokens.get(s) {
                    return Some((id, sb.len()));
                }
            }
        }
        None
    }

    /// Encode a stretch of non-special text into `out`. Runs the optional
    /// pre-tokenizer regex first; each piece is byte-encoded and BPE-merged
    /// independently.
    fn encode_segment_into(&self, segment: &str, out: &mut Vec<u32>) {
        match &self.pre_splitter {
            PreSplitter::None => {
                self.bpe_one_piece(segment, out);
            }
            PreSplitter::LlamaBpe(re, newline_alt) => {
                pre_split(re, *newline_alt, segment, |piece| {
                    self.bpe_one_piece(piece, out)
                });
            }
        }
    }

    /// Byte-encode `piece` and run greedy BPE merges. Appends the resulting
    /// ids to `out`.
    fn bpe_one_piece(&self, piece: &str, out: &mut Vec<u32>) {
        if piece.is_empty() {
            return;
        }
        if self.ignore_merges {
            let whole: String = piece
                .bytes()
                .map(|b| self.byte_encoder[b as usize])
                .collect();
            if let Some(&id) = self.vocab_to_id.get(&whole) {
                out.push(id);
                return;
            }
        }
        // Step 1+2: bytes → byte-encoded chars → initial token ids.
        let mut ids: Vec<u32> = Vec::with_capacity(piece.len());
        for b in piece.bytes() {
            let c = self.byte_encoder[b as usize];
            let s = c.to_string();
            // Single-char tokens always exist in a well-formed GPT-2 vocab.
            // If they don't, drop the byte rather than panic.
            if let Some(&id) = self.vocab_to_id.get(&s) {
                ids.push(id);
            }
        }

        // Step 3: greedy BPE within this piece.
        loop {
            let mut best_priority = u32::MAX;
            let mut best_idx: Option<usize> = None;
            let mut best_merged: u32 = 0;
            for i in 0..ids.len().saturating_sub(1) {
                if let Some(&(priority, merged)) = self.merges.get(&(ids[i], ids[i + 1])) {
                    if priority < best_priority {
                        best_priority = priority;
                        best_idx = Some(i);
                        best_merged = merged;
                    }
                }
            }
            match best_idx {
                Some(i) => {
                    ids[i] = best_merged;
                    ids.remove(i + 1);
                }
                None => break,
            }
        }

        out.extend_from_slice(&ids);
    }

    pub fn decode(&self, ids: &[u32]) -> String {
        let mut out_bytes: Vec<u8> = Vec::new();
        for &id in ids {
            out_bytes.extend_from_slice(self.token_bytes(id));
        }
        String::from_utf8_lossy(&out_bytes).into_owned()
    }

    /// The bytes one token contributes to the decoded text — possibly a
    /// partial UTF-8 character. Empty for an id outside the vocabulary.
    /// Read from the table built at load.
    pub fn token_bytes(&self, id: u32) -> &[u8] {
        self.table.get(id)
    }

    /// The table [`Self::token_bytes`] reads.
    pub fn byte_table(&self) -> &crate::ByteTable {
        &self.table
    }

    /// [`Self::token_bytes`] decoded afresh from the vocabulary entry,
    /// as it was before the table: what the table is built from, kept so
    /// tests can check the two agree for every id.
    pub fn token_bytes_uncached(&self, id: u32) -> Vec<u8> {
        let mut out = Vec::new();
        self.push_token_bytes(id, &mut out);
        out
    }

    fn push_token_bytes(&self, id: u32, out: &mut Vec<u8>) {
        let Some(token) = self.vocab.get(id as usize) else {
            return;
        };
        // If every char of the vocab entry is in the byte map, decode it
        // as bytes (the normal byte-BPE path). Otherwise this is a special
        // token (BOS/EOS/`<|...|>`) — append the literal string so it
        // round-trips.
        let all_in_byte_map = token.chars().all(|c| self.byte_decoder.contains_key(&c));
        if all_in_byte_map {
            for c in token.chars() {
                if let Some(&b) = self.byte_decoder.get(&c) {
                    out.push(b);
                }
            }
        } else {
            out.extend_from_slice(token.as_bytes());
        }
    }
}

pub(crate) mod helpers {
    use crate::LoadError;
    use aalpaca_gguf::GgufValue;

    pub fn string_array(v: &GgufValue, key: &'static str) -> Result<Vec<String>, LoadError> {
        let arr = v
            .as_array()
            .ok_or(LoadError::WrongMetadataType { key, want: "array" })?;
        let mut out = Vec::with_capacity(arr.items.len());
        for (i, item) in arr.items.iter().enumerate() {
            let s = item
                .as_str()
                .ok_or(LoadError::WrongArrayElementType { key, index: i })?;
            out.push(s.to_string());
        }
        Ok(out)
    }

    pub fn f32_array(v: &GgufValue, key: &'static str) -> Result<Vec<f32>, LoadError> {
        let arr = v
            .as_array()
            .ok_or(LoadError::WrongMetadataType { key, want: "array" })?;
        let mut out = Vec::with_capacity(arr.items.len());
        for (i, item) in arr.items.iter().enumerate() {
            let n = item
                .as_f32()
                .ok_or(LoadError::WrongArrayElementType { key, index: i })?;
            out.push(n);
        }
        Ok(out)
    }

    pub fn i32_array(v: &GgufValue, key: &'static str) -> Result<Vec<i32>, LoadError> {
        let arr = v
            .as_array()
            .ok_or(LoadError::WrongMetadataType { key, want: "array" })?;
        let mut out = Vec::with_capacity(arr.items.len());
        for (i, item) in arr.items.iter().enumerate() {
            let n = match item {
                GgufValue::I32(n) => *n,
                GgufValue::I16(n) => i32::from(*n),
                GgufValue::I8(n) => i32::from(*n),
                GgufValue::U8(n) => i32::from(*n),
                GgufValue::U16(n) => i32::from(*n),
                GgufValue::U32(n) => i32::try_from(*n)
                    .map_err(|_| LoadError::WrongArrayElementType { key, index: i })?,
                _ => return Err(LoadError::WrongArrayElementType { key, index: i }),
            };
            out.push(n);
        }
        Ok(out)
    }
}

/// Split `text` with one of the pre-tokenizer regexes above, restoring the
/// `\s+(?!\S)` alternative they had to drop. In the reference regex that
/// alternative comes just before the final `\s+`, so it only matters where
/// a match is whitespace from that final alternative: if such a run of two
/// or more characters is followed by a non-space, the lookahead stops one
/// character short, and that last character starts the next piece
/// (`" <"`, `" word"`). At the end of the text the whole run is one piece,
/// in both. In a pattern with the `\s*[\r\n]` alternative
/// (`newline_alt`), a whitespace match that ends in a line break came from
/// that alternative and stands; the GPT-2 pattern has none, so there every
/// whitespace run is the final alternative's.
fn pre_split<'t>(re: &Regex, newline_alt: bool, text: &'t str, mut piece: impl FnMut(&'t str)) {
    let mut at = 0;
    while let Some(m) = re.find_at(text, at) {
        let s = m.as_str();
        let mut end = m.end();
        let from_newline_alt = newline_alt && s.ends_with(['\r', '\n']);
        if end < text.len() && s.chars().all(char::is_whitespace) && !from_newline_alt {
            if let Some((last, _)) = s.char_indices().last().filter(|&(i, _)| i > 0) {
                end = m.start() + last;
            }
        }
        if m.start() > at {
            // Every character matches some alternative, so the regex
            // never skips text; keep any skipped bytes anyway.
            piece(&text[at..m.start()]);
        }
        piece(&text[m.start()..end]);
        at = end;
    }
    if at < text.len() {
        piece(&text[at..]);
    }
}

#[cfg(test)]
mod regex_tests {
    use super::*;

    fn split(text: &str) -> Vec<String> {
        split_with(LLAMA_BPE_REGEX, true, text)
    }

    fn split_with(pattern: &str, newline_alt: bool, text: &str) -> Vec<String> {
        let re = Regex::new(pattern).unwrap();
        let mut out = Vec::new();
        pre_split(&re, newline_alt, text, |p| out.push(p.to_string()));
        out
    }

    /// `\s+(?!\S)`: a whitespace run before a non-space keeps its last
    /// character for the next piece. The expected splits are llama.cpp's;
    /// the first two are from signals prompts whose token counts differed
    /// from Ollama's by 2 and 3 before this.
    #[test]
    fn whitespace_run_gives_its_last_space_to_the_next_piece() {
        let cases: &[(&str, &[&str])] = &[
            ("\">\n  <header", &["\">\n", " ", " <", "header"]),
            (
                "</p>\n        <p>",
                &["</", "p", ">\n", "       ", " <", "p", ">"],
            ),
            ("a  b", &["a", " ", " b"]),
            ("a   1", &["a", "  ", " ", "1"]),
            ("a \t b", &["a", " \t", " b"]),
            // One space: unchanged. A trailing run: one piece.
            ("a b", &["a", " b"]),
            ("a   ", &["a", "   "]),
            // A run ending in a line break is the newline alternative's.
            ("a  \n  b", &["a", "  \n", " ", " b"]),
            ("x\n\ny", &["x", "\n\n", "y"]),
        ];
        for (text, want) in cases {
            assert_eq!(split(text), *want, "{text:?}");
            assert_eq!(split(text).concat(), *text);
        }
        // The same rule holds for the other two patterns.
        assert_eq!(split_with(QWEN2_REGEX, true, "a  b"), ["a", " ", " b"]);
        assert_eq!(
            split_with(QWEN2_REGEX, true, "a  \n  b"),
            ["a", "  \n", " ", " b"]
        );
        assert_eq!(
            split_with(GPT2_DEFAULT_REGEX, false, "a  b"),
            ["a", " ", " b"]
        );
        // GPT-2 has no line-break alternative: `\s+(?!\S)` stops before
        // the newline, which then stands alone.
        assert_eq!(
            split_with(GPT2_DEFAULT_REGEX, false, "a  \nb"),
            ["a", "  ", "\n", "b"]
        );
    }

    #[test]
    fn llama_bpe_regex_splits_round_trip_simple_sentence() {
        let pieces = split("Hello, world!");
        let joined: String = pieces.join("");
        assert_eq!(joined, "Hello, world!");
    }

    #[test]
    fn llama_bpe_regex_split_known_input() {
        // "Hello" is one alphabetic run.
        let pieces = split("Hello");
        assert_eq!(pieces, vec!["Hello".to_string()]);

        // "Hello, world" splits "Hello" / "," / " world".
        let pieces = split("Hello, world");
        assert_eq!(
            pieces,
            vec!["Hello".to_string(), ",".to_string(), " world".to_string(),]
        );
    }

    /// The tekken splits, as Hugging Face's `Split` pre-tokenizer with
    /// the model's `tokenizer.json` pattern gives them (`tokenizers`
    /// 0.23.3): case runs split words, no contraction alternative, one
    /// digit at a time, `/` and line breaks ride on a punctuation run.
    #[test]
    fn tekken_regex_matches_the_reference_splits() {
        let cases: &[(&str, &[&str])] = &[
            (
                "HTTPServer XMLHttpRequest McDonald's iPhone",
                &[
                    "HTTPServer",
                    " XMLHttp",
                    "Request",
                    " Mc",
                    "Donald",
                    "'s",
                    " i",
                    "Phone",
                ],
            ),
            (
                "x = {'test': 'start'}",
                &["x", " =", " {'", "test", "':", " '", "start", "'}"],
            ),
            (
                "it'sx can't THEY'RE",
                &["it", "'sx", " can", "'t", " THEY", "'RE"],
            ),
            (
                "a  b\n\n  c   ",
                &["a", " ", " b", "\n\n", " ", " c", "   "],
            ),
            ("</p>//\n<br/>", &["</", "p", ">//\n", "<br", "/>"]),
            ("1234 3.14", &["1", "2", "3", "4", " ", "3", ".", "1", "4"]),
            (
                "caf\u{e9} e\u{301}t\u{e9} \u{394}\u{395}\u{396}abc",
                &["caf\u{e9}", " e\u{301}t\u{e9}", " \u{394}\u{395}\u{396}abc"],
            ),
        ];
        for (text, want) in cases {
            assert_eq!(split_with(TEKKEN_REGEX, true, text), *want, "{text:?}");
        }
    }

    #[test]
    fn tekken_is_a_known_pre_tokenizer() {
        let t = GptBpe::from_spec(GptBpeSpec {
            tokens: vec!["a".into(), "b".into(), "ab".into()],
            merges: vec![],
            pre: Some("tekken".into()),
            ..GptBpeSpec::default()
        })
        .unwrap();
        assert!(matches!(t.pre_splitter, PreSplitter::LlamaBpe(_, true)));
        // `ignore_merges`: a piece that is a vocabulary entry is that
        // token even with no merge to reach it.
        assert_eq!(t.encode("ab"), [2]);
        assert_eq!(t.encode("ba"), [1, 0]);
    }

    #[test]
    fn llama_bpe_regex_handles_contraction() {
        let pieces = split("don't");
        // "don" alphabetic + "'t" contraction
        assert_eq!(pieces, vec!["don".to_string(), "'t".to_string()]);
    }
}
