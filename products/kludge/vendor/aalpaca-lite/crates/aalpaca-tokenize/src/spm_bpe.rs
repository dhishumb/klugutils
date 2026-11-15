//! Llama-style SentencePiece BPE encoder/decoder.
//!
//! Used by Llama 1/2 and Mistral 7B (GGUF metadata
//! `tokenizer.ggml.model = "llama"`). The vocab is a list of "pieces" with
//! associated scores; the encode path:
//!
//! 1. **Normalize** the input by replacing ASCII spaces with `▁` (U+2581)
//!    and prepending a leading `▁` so the very first token has a word
//!    boundary marker.
//! 2. **Initialize** a symbol list — one symbol per Unicode scalar.
//! 3. **Heap-driven merge** — for every adjacent pair, if the concatenation
//!    is in the vocab, push a merge candidate keyed by score (lower score =
//!    earlier merge). Pop highest-priority, merge, regenerate candidates
//!    for the new left's neighbors. Repeat until the heap drains.
//! 4. **Emit tokens** — walk the surviving symbols left-to-right. Each
//!    symbol that's in the vocab emits its id; anything else falls back to
//!    byte tokens `<0xXX>` (one per UTF-8 byte of the surviving string).
//!
//! Special tokens (`<s>`, `</s>`, `<unk>`, plus any USER_DEFINED entries)
//! are scanned for in the raw input *before* normalization with a longest-
//! wins greedy pass; the runs between special-token hits are normalized
//! and BPE-encoded independently.
//!
//! **Gemma 4** (`tokenizer.ggml.pre = "gemma4"`) is the same vocabulary
//! shape driven differently, as Ollama's `tokenizer/bytepairencoding.go`
//! runs it with `WithSentencePieceNormalizer` (and HF `tokenizers` with
//! the model's `tokenizer.json`): spaces become `▁` with *no* leading `▁`
//! added; a run that is itself a vocabulary entry is that token; otherwise
//! adjacent pieces merge in the order of `tokenizer.ggml.merges` (rank,
//! then leftmost), a merge applying only when its result is a token; what
//! is left that is not a token falls back to `<0xXX>` byte tokens, found
//! by their text (the file types them NORMAL, not BYTE). Decoding keeps a
//! leading space. llama.cpp additionally splits runs at newlines; Ollama
//! does not, and Ollama is the reference here.

use std::collections::{BinaryHeap, HashMap};

use aalpaca_gguf::GgufFile;

use crate::LoadError;

/// GGUF metadata `tokenizer.ggml.token_type` values.
const TOKEN_TYPE_UNKNOWN: i32 = 2;
const TOKEN_TYPE_CONTROL: i32 = 3;
const TOKEN_TYPE_USER_DEFINED: i32 = 4;
const TOKEN_TYPE_BYTE: i32 = 6;

/// SentencePiece whitespace marker. UTF-8: 0xE2 0x96 0x81.
const SP_WS: char = '\u{2581}';

/// A loaded Llama-style SentencePiece BPE tokenizer.
pub struct LlamaSp {
    vocab: Vec<String>,
    vocab_to_id: HashMap<String, u32>,
    scores: Vec<f32>,
    /// id of `<0xXX>` byte-fallback tokens, indexed by byte value.
    byte_fallback: [Option<u32>; 256],
    bos_token_id: Option<u32>,
    eos_token_id: Option<u32>,
    unk_token_id: Option<u32>,
    bos_token: Option<String>,
    eos_token: Option<String>,
    /// CONTROL + USER_DEFINED tokens, keyed by literal string (e.g. `<s>`).
    special_tokens: HashMap<String, u32>,
    /// Special strings ordered by length descending, for longest-match scan.
    specials_by_len: Vec<String>,
    /// Per-id: the token is CONTROL (`<s>`, `</s>`, chat markers) —
    /// structure, not text the model writes.
    control: Vec<bool>,
    /// Sorted ids that end a reply; see [`crate::Tokenizer::eog_token_ids`].
    eog: Vec<u32>,
    /// Whether a prompt starts with BOS. `tokenizer.ggml.add_bos_token`
    /// metadata (llama.cpp's default for SentencePiece: on).
    add_bos: bool,
    /// Whether a prompt ends with EOS. `tokenizer.ggml.add_eos_token`
    /// metadata (default off).
    add_eos: bool,
    chat_template: Option<String>,
    /// Gemma 4's merge-rank BPE: `(left id, right id) -> (rank, merged id)`
    /// for every merge whose parts and result are tokens. `None`: the
    /// score-ordered SentencePiece merge.
    merges: Option<HashMap<(u32, u32), (u32, u32)>>,
    /// Classic SentencePiece: prepend `▁` to every run and drop one
    /// leading space when decoding. Off for Gemma 4.
    space_prefix: bool,
    /// Every token's bytes, built once from [`Self::token_bytes_uncached`]
    /// (which reads only the vocabulary and the BOS / EOS ids, none of
    /// which change after construction).
    table: crate::ByteTable,
}

/// In-memory inputs for constructing [`LlamaSp`] outside of GGUF loading
/// (mostly for tests).
pub struct LlamaSpSpec {
    pub vocab: Vec<String>,
    pub scores: Vec<f32>,
    pub token_types: Vec<i32>,
    pub bos_token_id: Option<u32>,
    pub eos_token_id: Option<u32>,
    pub unk_token_id: Option<u32>,
    pub add_bos: bool,
    pub chat_template: Option<String>,
}

impl LlamaSp {
    pub fn from_spec(spec: LlamaSpSpec) -> Result<Self, LoadError> {
        let LlamaSpSpec {
            vocab,
            scores,
            token_types,
            bos_token_id,
            eos_token_id,
            unk_token_id,
            add_bos,
            chat_template,
        } = spec;

        if vocab.len() != scores.len() || vocab.len() != token_types.len() {
            return Err(LoadError::BadMerge {
                index: 0,
                merge: String::new(),
                reason: "vocab / scores / token_types length mismatch",
            });
        }

        let mut vocab_to_id = HashMap::with_capacity(vocab.len());
        for (id, piece) in vocab.iter().enumerate() {
            vocab_to_id.insert(piece.clone(), id as u32);
        }

        // Byte fallback: tokens of type BYTE come as `<0xXX>` strings.
        let mut byte_fallback: [Option<u32>; 256] = [None; 256];
        for (id, ty) in token_types.iter().enumerate() {
            if *ty == TOKEN_TYPE_BYTE {
                let piece = &vocab[id];
                if let Some(byte) = parse_byte_token(piece) {
                    byte_fallback[byte as usize] = Some(id as u32);
                }
            }
        }

        // Special tokens: CONTROL + USER_DEFINED. (UNKNOWN handled separately.)
        let mut special_tokens = HashMap::new();
        for (id, ty) in token_types.iter().enumerate() {
            if *ty == TOKEN_TYPE_CONTROL || *ty == TOKEN_TYPE_USER_DEFINED {
                special_tokens.insert(vocab[id].clone(), id as u32);
            }
            if *ty == TOKEN_TYPE_UNKNOWN && unk_token_id.is_none() {
                // some GGUFs flag UNK by type rather than the explicit id key.
                // Keep going; the explicit id (if set) wins.
            }
        }
        let mut specials_by_len: Vec<String> = special_tokens.keys().cloned().collect();
        specials_by_len.sort_by_key(|s| std::cmp::Reverse(s.len()));
        let control: Vec<bool> = token_types
            .iter()
            .map(|&t| t == TOKEN_TYPE_CONTROL)
            .collect();

        let bos_token = bos_token_id.and_then(|i| vocab.get(i as usize).cloned());
        let eos_token = eos_token_id.and_then(|i| vocab.get(i as usize).cloned());
        let eog = crate::end_of_generation_ids(&vocab, &[eos_token_id]);

        let mut t = Self {
            vocab,
            vocab_to_id,
            scores,
            byte_fallback,
            bos_token_id,
            eos_token_id,
            unk_token_id,
            bos_token,
            eos_token,
            special_tokens,
            specials_by_len,
            control,
            eog,
            add_bos,
            add_eos: false,
            chat_template,
            merges: None,
            space_prefix: true,
            table: crate::ByteTable::default(),
        };
        t.table = crate::ByteTable::build(t.vocab.len(), |id, out| t.push_token_bytes(id, out));
        Ok(t)
    }

    /// Switch to Gemma 4's merge-rank BPE (see the module docs) with the
    /// `tokenizer.ggml.merges` list, rank = position: `"left right"`
    /// strings. Merges whose parts or result are not tokens can never
    /// apply and are dropped. Byte-fallback tokens are found by their
    /// `<0xXX>` text when the vocabulary does not type them.
    pub fn into_merge_bpe(mut self, merges: &[String]) -> Self {
        let mut map = HashMap::with_capacity(merges.len());
        for (rank, m) in merges.iter().enumerate() {
            // Tokens hold `▁`, never a space: the first space separates.
            let Some((l, r)) = m.split_once(' ') else {
                continue;
            };
            let (Some(&li), Some(&ri)) = (self.vocab_to_id.get(l), self.vocab_to_id.get(r)) else {
                continue;
            };
            let Some(&mi) = self.vocab_to_id.get(&format!("{l}{r}")) else {
                continue;
            };
            map.entry((li, ri)).or_insert((rank as u32, mi));
        }
        for b in 0..=255u8 {
            if self.byte_fallback[b as usize].is_none() {
                if let Some(&id) = self.vocab_to_id.get(&format!("<0x{b:02X}>")) {
                    self.byte_fallback[b as usize] = Some(id);
                }
            }
        }
        self.merges = Some(map);
        self.space_prefix = false;
        self
    }

    /// Whether decoding drops one leading space (classic SentencePiece;
    /// not Gemma 4, whose encoder adds no leading `▁`).
    pub fn strips_leading_space(&self) -> bool {
        self.space_prefix
    }

    pub fn from_gguf(gguf: &GgufFile) -> Result<Self, LoadError> {
        use crate::byte_bpe::helpers;

        let tokens_v = gguf
            .metadata("tokenizer.ggml.tokens")
            .ok_or(LoadError::MissingMetadata("tokenizer.ggml.tokens"))?;
        let vocab = helpers::string_array(tokens_v, "tokenizer.ggml.tokens")?;

        let scores_v = gguf
            .metadata("tokenizer.ggml.scores")
            .ok_or(LoadError::MissingMetadata("tokenizer.ggml.scores"))?;
        let scores = helpers::f32_array(scores_v, "tokenizer.ggml.scores")?;

        let token_types_v = gguf
            .metadata("tokenizer.ggml.token_type")
            .ok_or(LoadError::MissingMetadata("tokenizer.ggml.token_type"))?;
        let token_types = helpers::i32_array(token_types_v, "tokenizer.ggml.token_type")?;

        let bos_token_id = gguf.metadata_u32("tokenizer.ggml.bos_token_id");
        let eos_token_id = gguf.metadata_u32("tokenizer.ggml.eos_token_id");
        let unk_token_id = gguf.metadata_u32("tokenizer.ggml.unknown_token_id");
        let pre = gguf.metadata_str("tokenizer.ggml.pre");
        // llama.cpp forces BOS on for Gemma 4, whose GGUFs say
        // `add_bos_token = false` while the model needs it
        // (ggml-org/llama.cpp#21500); its chat template writes `<bos>`.
        let add_bos = pre == Some("gemma4")
            || gguf
                .metadata_bool("tokenizer.ggml.add_bos_token")
                .unwrap_or(true);
        let add_eos = gguf
            .metadata_bool("tokenizer.ggml.add_eos_token")
            .unwrap_or(false);
        let chat_template = gguf
            .metadata_str("tokenizer.chat_template")
            .map(|s| s.to_string());

        let eot = gguf.metadata_u32("tokenizer.ggml.eot_token_id");
        let eom = gguf.metadata_u32("tokenizer.ggml.eom_token_id");
        // Gemma 4 lists every id that ends a reply: `<eos>`, `<turn|>`
        // (end of turn, the usual stop) and `<|tool_response>` (the model
        // hands over to a tool).
        let eos_ids: Vec<Option<u32>> = gguf
            .metadata("tokenizer.ggml.eos_token_ids")
            .and_then(|v| v.as_array())
            .map(|a| a.items.iter().map(|v| v.as_u32()).collect())
            .unwrap_or_default();
        let merge_bpe = pre == Some("gemma4");
        let merges = if merge_bpe {
            let v = gguf
                .metadata("tokenizer.ggml.merges")
                .ok_or(LoadError::MissingMetadata("tokenizer.ggml.merges"))?;
            Some(helpers::string_array(v, "tokenizer.ggml.merges")?)
        } else {
            None
        };
        let mut t = Self::from_spec(LlamaSpSpec {
            vocab,
            scores,
            token_types,
            bos_token_id,
            eos_token_id,
            unk_token_id,
            add_bos,
            chat_template,
        })?;
        let mut declared = vec![eos_token_id, eot, eom];
        declared.extend(eos_ids);
        t.eog = crate::end_of_generation_ids(&t.vocab, &declared);
        t.add_eos = add_eos;
        if let Some(m) = merges {
            t = t.into_merge_bpe(&m);
        }
        Ok(t)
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
    /// The token that decodes to exactly the byte `b`: its byte-fallback
    /// token, or else a one-character piece.
    pub fn byte_token(&self, b: u8) -> Option<u32> {
        if let Some(id) = self.byte_fallback[b as usize] {
            return Some(id);
        }
        let piece = if b == b' ' {
            SP_WS.to_string()
        } else if b.is_ascii() {
            (b as char).to_string()
        } else {
            return None;
        };
        let id = *self.vocab_to_id.get(&piece)?;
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
    pub fn add_bos(&self) -> bool {
        self.add_bos
    }

    /// Whether a prompt ends with EOS ([`Self::encode`]).
    pub fn add_eos(&self) -> bool {
        self.add_eos
    }

    /// A prompt's ids: BOS first when [`Self::add_bos`], EOS last when
    /// [`Self::add_eos`], each only when the text did not already supply
    /// it ([`crate::frame_prompt`]).
    pub fn encode(&self, text: &str) -> Vec<u32> {
        self.encode_with(text, true)
    }

    /// [`Self::encode`] with the framing decided by the caller: a piece
    /// of a prompt that continues earlier text (the text after an image)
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
        let mut out = Vec::new();

        // Greedy longest-wins special-token scan over the raw input; the
        // runs of text between matches are BPE-encoded whole.
        let bytes = text.as_bytes();
        let special_at = |at: usize| -> Option<(u32, usize)> {
            let rest = &bytes[at..];
            self.specials_by_len
                .iter()
                .find(|sp| rest.starts_with(sp.as_bytes()))
                .map(|sp| (self.special_tokens[sp], sp.len()))
        };
        let mut run: Vec<u8> = Vec::new();
        let mut cursor = 0;
        while cursor < bytes.len() {
            // A special's string behind a text mark is message text: it
            // joins the run and the mark is dropped (see
            // [`crate::text_mark`]).
            if let Some(r) = crate::text_mark::marked_special(&bytes[cursor..], |at| {
                special_at(cursor + at).map(|(_, len)| len)
            }) {
                run.extend_from_slice(&bytes[cursor + r.start..cursor + r.end]);
                cursor += r.end;
                continue;
            }
            if let Some((id, len)) = special_at(cursor) {
                if !run.is_empty() {
                    self.encode_run_into(std::str::from_utf8(&run).unwrap_or(""), &mut out);
                    run.clear();
                }
                out.push(id);
                cursor += len;
                continue;
            }
            run.push(bytes[cursor]);
            cursor += 1;
        }
        if !run.is_empty() {
            self.encode_run_into(std::str::from_utf8(&run).unwrap_or(""), &mut out);
        }
        out
    }

    fn encode_run_into(&self, run: &str, out: &mut Vec<u32>) {
        if run.is_empty() {
            return;
        }
        if let Some(merges) = &self.merges {
            self.encode_run_merges(run, merges, out);
            return;
        }

        // Normalize: ASCII space → ▁, plus a leading ▁ if the input doesn't
        // already start with one.
        let mut normalized = String::with_capacity(run.len() + 1);
        if !run.starts_with(SP_WS) && !run.starts_with(' ') {
            normalized.push(SP_WS);
        }
        for c in run.chars() {
            if c == ' ' {
                normalized.push(SP_WS);
            } else {
                normalized.push(c);
            }
        }

        // Build a doubly-linked symbol list, one symbol per char.
        let mut symbols: Vec<Symbol> = normalized
            .char_indices()
            .map(|(start, c)| Symbol {
                start,
                len: c.len_utf8(),
                prev: -1,
                next: -1,
            })
            .collect();
        for i in 0..symbols.len() {
            symbols[i].prev = if i == 0 { -1 } else { (i - 1) as i32 };
            symbols[i].next = if i + 1 == symbols.len() {
                -1
            } else {
                (i + 1) as i32
            };
        }

        // Build initial merge-candidate heap.
        let mut heap: BinaryHeap<Candidate> = BinaryHeap::new();
        for i in 0..symbols.len().saturating_sub(1) {
            self.maybe_push_candidate(&normalized, &symbols, i, i + 1, &mut heap);
        }

        // Greedy merge loop.
        while let Some(c) = heap.pop() {
            let left_idx = c.left as usize;
            let right_idx = c.right as usize;
            // Stale candidate if either side has been merged into another.
            if symbols[left_idx].len == 0 || symbols[right_idx].len == 0 {
                continue;
            }
            // Stale if the merged length no longer matches (a merge on
            // either side could have grown the piece).
            let current_len = symbols[left_idx].len + symbols[right_idx].len;
            if current_len != c.merged_len as usize {
                continue;
            }
            // Confirm the right neighbor link still points at right_idx.
            if symbols[left_idx].next != c.right {
                continue;
            }

            // Apply the merge: extend left, mark right as dead.
            symbols[left_idx].len = current_len;
            let new_next = symbols[right_idx].next;
            symbols[left_idx].next = new_next;
            if new_next >= 0 {
                symbols[new_next as usize].prev = c.left;
            }
            symbols[right_idx].len = 0;

            // New candidates with left's new neighbors.
            let prev = symbols[left_idx].prev;
            if prev >= 0 {
                self.maybe_push_candidate(
                    &normalized,
                    &symbols,
                    prev as usize,
                    left_idx,
                    &mut heap,
                );
            }
            if new_next >= 0 {
                self.maybe_push_candidate(
                    &normalized,
                    &symbols,
                    left_idx,
                    new_next as usize,
                    &mut heap,
                );
            }
        }

        // Walk the surviving symbols left-to-right; emit ids.
        let mut idx = 0i32;
        while idx >= 0 && (idx as usize) < symbols.len() && symbols[idx as usize].len == 0 {
            // Skip dead head (shouldn't happen since merges only kill 'right').
            idx = symbols[idx as usize].next;
        }
        while idx >= 0 {
            let s = &symbols[idx as usize];
            if s.len > 0 {
                let piece = &normalized[s.start..s.start + s.len];
                if let Some(&id) = self.vocab_to_id.get(piece) {
                    out.push(id);
                } else {
                    // Byte fallback.
                    for &b in piece.as_bytes() {
                        if let Some(id) = self.byte_fallback[b as usize] {
                            out.push(id);
                        } else if let Some(unk) = self.unk_token_id {
                            out.push(unk);
                        }
                        // else silently drop.
                    }
                }
            }
            idx = s.next;
        }
    }

    /// Gemma 4's merge-rank BPE over one run between special tokens.
    fn encode_run_merges(
        &self,
        run: &str,
        merges: &HashMap<(u32, u32), (u32, u32)>,
        out: &mut Vec<u32>,
    ) {
        let normalized: String = run
            .chars()
            .map(|c| if c == ' ' { SP_WS } else { c })
            .collect();
        // A run that is a token is that token.
        if let Some(&id) = self.vocab_to_id.get(&normalized) {
            out.push(id);
            return;
        }
        // One symbol per character: its byte span, its token id (if the
        // character is one), and links.
        let mut start = Vec::new();
        let mut len = Vec::new();
        let mut id: Vec<Option<u32>> = Vec::new();
        let mut buf = [0u8; 4];
        for (s, c) in normalized.char_indices() {
            start.push(s);
            len.push(c.len_utf8());
            id.push(
                self.vocab_to_id
                    .get(c.encode_utf8(&mut buf) as &str)
                    .copied(),
            );
        }
        let n = start.len();
        let mut next: Vec<usize> = (1..=n).collect(); // n = none
        let mut prev: Vec<usize> = (0..n).map(|i| i.wrapping_sub(1)).collect();
        // Min-heap on (rank, left position): rank order, leftmost first
        // among equal ranks. Entries carry the pair's ids at push time;
        // a pair whose sides changed since is stale.
        let mut heap = BinaryHeap::new();
        let push = |heap: &mut BinaryHeap<std::cmp::Reverse<(u32, usize, u32, u32)>>,
                    id: &[Option<u32>],
                    l: usize,
                    r: usize| {
            if let (Some(a), Some(b)) = (id[l], id[r]) {
                if let Some(&(rank, _)) = merges.get(&(a, b)) {
                    heap.push(std::cmp::Reverse((rank, l, a, b)));
                }
            }
        };
        for i in 0..n.saturating_sub(1) {
            push(&mut heap, &id, i, i + 1);
        }
        while let Some(std::cmp::Reverse((_, l, a, b))) = heap.pop() {
            let r = next[l];
            if len[l] == 0 || r >= n || id[l] != Some(a) || id[r] != Some(b) {
                continue;
            }
            let (_, merged) = merges[&(a, b)];
            len[l] += len[r];
            id[l] = Some(merged);
            len[r] = 0;
            next[l] = next[r];
            if next[l] < n {
                prev[next[l]] = l;
            }
            if prev[l] < n {
                push(&mut heap, &id, prev[l], l);
            }
            if next[l] < n {
                push(&mut heap, &id, l, next[l]);
            }
        }
        let mut i = 0;
        while i < n {
            if len[i] > 0 {
                match id[i] {
                    Some(t) => out.push(t),
                    None => {
                        for &b in &normalized.as_bytes()[start[i]..start[i] + len[i]] {
                            if let Some(t) = self.byte_fallback[b as usize] {
                                out.push(t);
                            } else if let Some(unk) = self.unk_token_id {
                                out.push(unk);
                            }
                        }
                    }
                }
            }
            i = next[i];
        }
    }

    fn maybe_push_candidate(
        &self,
        text: &str,
        symbols: &[Symbol],
        left: usize,
        right: usize,
        heap: &mut BinaryHeap<Candidate>,
    ) {
        let l = &symbols[left];
        let r = &symbols[right];
        if l.len == 0 || r.len == 0 {
            return;
        }
        let merged_start = l.start;
        let merged_end = r.start + r.len;
        let piece = &text[merged_start..merged_end];
        if let Some(&id) = self.vocab_to_id.get(piece) {
            let score = self.scores[id as usize];
            heap.push(Candidate {
                score,
                left: left as i32,
                right: right as i32,
                merged_len: (merged_end - merged_start) as u32,
            });
        }
    }

    pub fn decode(&self, ids: &[u32]) -> String {
        let mut bytes: Vec<u8> = Vec::new();
        for &id in ids {
            bytes.extend_from_slice(self.token_bytes(id));
        }
        // The encoder's normalization adds a leading ▁ when the input didn't
        // already begin with whitespace; strip the corresponding leading
        // space from the decoded text.
        let s = String::from_utf8_lossy(&bytes).into_owned();
        if !self.space_prefix {
            return s;
        }
        if let Some(stripped) = s.strip_prefix(' ') {
            stripped.to_string()
        } else {
            s
        }
    }
}

/// Doubly-linked list node into the normalized text buffer.
#[derive(Clone)]
struct Symbol {
    start: usize,
    /// Length in bytes. 0 means "merged into a neighbor" (tombstoned).
    len: usize,
    prev: i32,
    next: i32,
}

/// Heap candidate. Ordered so the highest-priority merge (lowest score) pops
/// first. `merged_len` is recorded at push time to detect stale candidates.
#[derive(Clone)]
struct Candidate {
    score: f32,
    left: i32,
    right: i32,
    merged_len: u32,
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.score == other.score
    }
}
impl Eq for Candidate {}
impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // BinaryHeap is a max-heap; we want LOWEST score to pop first.
        // Treat NaN as +∞ (it stays in the heap longer, harmless).
        other
            .score
            .partial_cmp(&self.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    }
}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl LlamaSp {
    /// The bytes one token contributes to the decoded text: a raw byte
    /// for `<0xXX>` fallbacks, the piece with `▁` as a space otherwise,
    /// nothing for BOS/EOS or an id outside the vocabulary. Read from the
    /// table built at load.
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

    fn push_token_bytes(&self, id: u32, bytes: &mut Vec<u8>) {
        if (id as usize) >= self.vocab.len() {
            return;
        }
        // Skip BOS/EOS — they're structural, not part of the output text.
        if Some(id) == self.bos_token_id || Some(id) == self.eos_token_id {
            return;
        }
        let piece = &self.vocab[id as usize];
        // Byte-fallback tokens decode to their raw byte value.
        if let Some(byte) = parse_byte_token(piece) {
            bytes.push(byte);
            return;
        }
        // Otherwise emit the piece's chars, with the SentencePiece
        // whitespace marker → ASCII space.
        for c in piece.chars() {
            if c == SP_WS {
                bytes.push(b' ');
            } else {
                let mut buf = [0u8; 4];
                let s = c.encode_utf8(&mut buf);
                bytes.extend_from_slice(s.as_bytes());
            }
        }
    }
}

/// Parse a `<0xXX>` byte-fallback token into the byte value, if applicable.
fn parse_byte_token(piece: &str) -> Option<u8> {
    if piece.len() != 6 {
        return None;
    }
    let b = piece.as_bytes();
    if b[0] != b'<' || b[1] != b'0' || b[2] != b'x' || b[5] != b'>' {
        return None;
    }
    let hi = hex(b[3])?;
    let lo = hex(b[4])?;
    Some((hi << 4) | lo)
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'F' => Some(c - b'A' + 10),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gemma 4's mode on a hand-built vocabulary: merges by rank (not by
    /// score — the scores here would merge the other way), leftmost first
    /// among equal ranks, a run that is a token taken whole, byte fallback
    /// found by `<0xXX>` text on NORMAL-typed tokens, no `▁` prefix, and a
    /// decode that keeps a leading space.
    fn merge_bpe() -> LlamaSp {
        let vocab: Vec<String> = [
            "<pad>",
            "<eos>",
            "<bos>",
            "a",
            "b",
            "c",
            "ab",
            "bc",
            "abc",
            "\u{2581}",
            "\u{2581}a",
            "<0xC3>",
            "<0xA9>",
            "aa",
            "x",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let n = vocab.len();
        let token_types = (0..n).map(|i| if i < 3 { 3 } else { 1 }).collect();
        // Scores that would prefer `▁a` over `ab` and `bc` over `ab`.
        let scores = (0..n).map(|i| -(i as f32)).collect();
        let merges: Vec<String> = ["a b", "b c", "ab c", "\u{2581} a", "a a"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        LlamaSp::from_spec(LlamaSpSpec {
            vocab,
            scores,
            token_types,
            bos_token_id: Some(2),
            eos_token_id: Some(1),
            unk_token_id: None,
            add_bos: false,
            chat_template: None,
        })
        .unwrap()
        .into_merge_bpe(&merges)
    }

    #[test]
    fn merge_bpe_follows_ranks_and_leftmost_ties() {
        let t = merge_bpe();
        assert_eq!(t.encode("abc"), vec![8], "a run that is a token");
        assert_eq!(t.encode("abcx"), vec![8, 14], "a b, then ab c");
        assert_eq!(
            t.encode(" ab"),
            vec![9, 6],
            "a b (rank 0) before \u{2581} a (rank 3)"
        );
        assert_eq!(t.encode(" a"), vec![10]);
        assert_eq!(
            t.encode("aaa"),
            vec![13, 3],
            "equal ranks merge leftmost first"
        );
        assert_eq!(t.encode("a"), vec![3], "no \u{2581} prefix");
        assert_eq!(t.encode("é"), vec![11, 12], "byte fallback by text");
        assert_eq!(
            t.encode("<bos>ab"),
            vec![2, 6],
            "control tokens split first"
        );
        assert_eq!(t.decode(&[10, 6]), " aab", "the leading space stays");
        assert!(!t.strips_leading_space());
    }

    /// Tiny fixture: vocab covers single chars + a few merges, with scores
    /// such that lower score = higher priority.
    fn fixture_spec() -> LlamaSpSpec {
        // Tokens:
        //   0..=255: byte fallback tokens (we only register the ones we need
        //            so byte-fallback table works for the chars we use)
        //   256: <unk>
        //   257: <s>
        //   258: </s>
        //   259..: pieces
        let mut vocab: Vec<String> = Vec::new();
        let mut scores: Vec<f32> = Vec::new();
        let mut token_types: Vec<i32> = Vec::new();

        // Byte fallback for first 256 bytes.
        for b in 0..256u32 {
            vocab.push(format!("<0x{:02X}>", b));
            scores.push(0.0);
            token_types.push(TOKEN_TYPE_BYTE);
        }

        // Add specials.
        vocab.push("<unk>".to_string());
        scores.push(0.0);
        token_types.push(TOKEN_TYPE_UNKNOWN);
        let unk_id = (vocab.len() - 1) as u32;

        vocab.push("<s>".to_string());
        scores.push(0.0);
        token_types.push(TOKEN_TYPE_CONTROL);
        let bos_id = (vocab.len() - 1) as u32;

        vocab.push("</s>".to_string());
        scores.push(0.0);
        token_types.push(TOKEN_TYPE_CONTROL);
        let eos_id = (vocab.len() - 1) as u32;

        // Single-char pieces with neutral scores (-1.0). Lower than these
        // means higher priority.
        let single_chars = ["▁", "h", "e", "l", "o", "w", "r", "d", "▁h", "▁w", " ", "i"];
        for c in &single_chars {
            vocab.push((*c).to_string());
            scores.push(-1.0);
            token_types.push(1);
        }

        // Multi-char pieces (merges) with progressively lower scores. Each
        // piece must be reachable by a chain of vocab pieces from
        // single-char symbols — `world` can't form unless `wor` and `worl`
        // also live in the vocab.
        let multis = [
            ("he", -2.0),
            ("lo", -2.0),
            ("hel", -3.0),
            ("hell", -4.0),
            ("hello", -5.0),
            ("▁hello", -7.0),
            ("wo", -1.5),
            ("wor", -3.0),
            ("worl", -3.5),
            ("world", -4.0),
            ("▁world", -6.0),
        ];
        for (s, sc) in &multis {
            vocab.push((*s).to_string());
            scores.push(*sc);
            token_types.push(1);
        }

        LlamaSpSpec {
            vocab,
            scores,
            token_types,
            bos_token_id: Some(bos_id),
            eos_token_id: Some(eos_id),
            unk_token_id: Some(unk_id),
            add_bos: false,
            chat_template: None,
        }
    }

    #[test]
    fn parses_byte_token() {
        assert_eq!(parse_byte_token("<0x20>"), Some(0x20));
        assert_eq!(parse_byte_token("<0xFF>"), Some(0xFF));
        assert_eq!(parse_byte_token("<0x00>"), Some(0x00));
        assert_eq!(parse_byte_token("hello"), None);
        assert_eq!(parse_byte_token("<0xGG>"), None);
    }

    #[test]
    fn encodes_known_merge_in_one_token() {
        let tok = LlamaSp::from_spec(fixture_spec()).unwrap();
        let ids = tok.encode("hello");
        // Encoder prepends ▁; vocab has "▁hello" at -7.0 which is the lowest
        // score → should merge to one token.
        assert_eq!(ids.len(), 1);
        let piece = &tok.vocab[ids[0] as usize];
        assert_eq!(piece, "▁hello");
    }

    #[test]
    fn encodes_two_word_phrase_with_word_boundary_markers() {
        let tok = LlamaSp::from_spec(fixture_spec()).unwrap();
        let ids = tok.encode("hello world");
        // Expect [▁hello, ▁world] with the second ▁ replacing the space.
        assert_eq!(ids.len(), 2);
        assert_eq!(tok.vocab[ids[0] as usize], "▁hello");
        assert_eq!(tok.vocab[ids[1] as usize], "▁world");
    }

    #[test]
    fn unknown_char_falls_back_to_byte_tokens() {
        let tok = LlamaSp::from_spec(fixture_spec()).unwrap();
        // 'z' isn't in the fixture vocab → must byte-fallback.
        let ids = tok.encode("z");
        // We get the leading ▁ token then a byte fallback for 'z'.
        // The first id is "▁" (single-char vocab entry), the second is <0x7A>.
        assert!(ids.len() >= 2);
        let last = ids[ids.len() - 1];
        assert_eq!(tok.vocab[last as usize], "<0x7A>");
    }

    #[test]
    fn encode_then_decode_round_trips_basic_phrase() {
        let tok = LlamaSp::from_spec(fixture_spec()).unwrap();
        let ids = tok.encode("hello world");
        let text = tok.decode(&ids);
        assert_eq!(text, "hello world");
    }

    #[test]
    fn special_token_in_input_emits_its_id() {
        let tok = LlamaSp::from_spec(fixture_spec()).unwrap();
        let ids = tok.encode("<s>hello</s>");
        // Expect: bos id, ▁hello, eos id.
        assert_eq!(ids.first().copied(), tok.bos_token_id);
        assert_eq!(ids.last().copied(), tok.eos_token_id);
    }

    /// A control token's string behind a text mark is text: spelled in
    /// ordinary pieces, the mark gone, decoding back to the string; the
    /// same string unmarked is still the token.
    #[test]
    fn a_marked_control_string_encodes_as_text() {
        let tok = LlamaSp::from_spec(fixture_spec()).unwrap();
        let eos = tok.eos_token_id.unwrap();
        let controls = crate::ControlStrings::new(tok.control_strings());
        assert_eq!(controls.as_slice(), ["</s>", "<s>"]);
        let body = "hello</s>world";
        let marked = crate::text_mark::protect(body, &controls);
        let ids = tok.encode_with(&marked, false);
        assert!(!ids.contains(&eos), "{ids:?}");
        assert_eq!(tok.decode(&ids), body);
        assert!(tok.encode_with(body, false).contains(&eos));
        // Text without a control string: the same ids, marks or not.
        let plain = "hello world";
        assert_eq!(
            tok.encode_with(&crate::text_mark::protect(plain, &controls), false),
            tok.encode_with(plain, false)
        );
    }

    #[test]
    fn control_tokens_are_flagged_and_text_is_not() {
        let tok = LlamaSp::from_spec(fixture_spec()).unwrap();
        assert!(tok.is_control(tok.bos_token_id.unwrap()));
        assert!(tok.is_control(tok.eos_token_id.unwrap()));
        assert!(!tok.is_control(b'a' as u32), "a byte-fallback token");
        assert!(!tok.is_control(u32::MAX), "out of range");
    }

    #[test]
    fn byte_token_uses_byte_fallback() {
        let tok = LlamaSp::from_spec(fixture_spec()).unwrap();
        for b in [b'"', b'}', b' ', b'n', 0xe2] {
            let id = tok.byte_token(b).expect("fallback");
            assert_eq!(tok.token_bytes(id), vec![b]);
        }
    }

    #[test]
    fn add_bos_prepends_when_enabled() {
        let mut spec = fixture_spec();
        spec.add_bos = true;
        let bos = spec.bos_token_id.unwrap();
        let tok = LlamaSp::from_spec(spec).unwrap();
        let ids = tok.encode("hello");
        assert_eq!(ids[0], bos);
    }

    /// A text that already starts with BOS (a chat template's `<s>`)
    /// keeps exactly one; continuation text takes none; EOS is appended
    /// once when the vocabulary says so.
    #[test]
    fn framing_never_doubles_bos_or_eos() {
        let mut spec = fixture_spec();
        spec.add_bos = true;
        let (bos, eos) = (spec.bos_token_id.unwrap(), spec.eos_token_id.unwrap());
        let mut tok = LlamaSp::from_spec(spec).unwrap();
        let plain = tok.encode("hello");
        let spelled = tok.encode("<s>hello");
        assert_eq!(spelled, plain, "the spelled BOS is the one BOS");
        assert_eq!(spelled.iter().filter(|&&i| i == bos).count(), 1);
        assert_ne!(tok.encode_with("hello", false).first(), Some(&bos));

        tok.add_eos = true;
        let ids = tok.encode("hello");
        assert_eq!((ids.first(), ids.last()), (Some(&bos), Some(&eos)));
        assert_eq!(tok.encode("hello</s>"), ids, "a spelled EOS is not doubled");
        assert_ne!(tok.encode_with("hello", false).last(), Some(&eos));
    }
}
