//! BERT WordPiece tokenizer (`tokenizer.ggml.model = "bert"`), as used by
//! `nomic-embed-text` and the BERT family of embedding models.
//!
//! Two stages, both first-party:
//!
//! 1. **Basic tokenization** (the uncased variant): control characters
//!    dropped, whitespace normalised, CJK ideographs isolated, text
//!    lower-cased with Latin accents stripped, punctuation split into
//!    its own tokens, then split on whitespace.
//! 2. **WordPiece**: each word is greedily matched against the vocab,
//!    longest piece first; continuation pieces carry the `##` prefix;
//!    a word with no valid segmentation (or longer than 100 characters)
//!    becomes `[UNK]`.
//!
//! Accent stripping covers the Latin-1 Supplement and Latin Extended-A
//! ranges with a hand-rolled table rather than a full Unicode
//! decomposition; other scripts pass through unchanged. That is the
//! whole of what an uncased English embedding vocab can represent
//! anyway.
//!
//! `encode` returns the piece ids only; callers that need `[CLS]` …
//! `[SEP]` framing (every BERT encoder does) wrap with
//! [`WordPiece::cls_token_id`] / [`WordPiece::sep_token_id`].

use std::collections::HashMap;

use aalpaca_gguf::GgufFile;

use crate::LoadError;
use crate::byte_bpe::helpers;

/// Longest word WordPiece will try to segment; longer words are `[UNK]`.
const MAX_WORD_CHARS: usize = 100;

pub struct WordPiece {
    vocab: HashMap<String, u32>,
    tokens: Vec<String>,
    unk: u32,
    cls: u32,
    sep: u32,
    pad: u32,
    normalization: Normalization,
}

/// How text is normalised before WordPiece matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Normalization {
    /// BERT's uncased basic tokenizer: lower-case, strip Latin accents,
    /// split every ASCII punctuation and symbol character and the
    /// Unicode punctuation blocks, isolate CJK ideographs. What
    /// bert-base-uncased vocabularies (nomic-embed-text) were trained
    /// with.
    #[default]
    Uncased,
    /// What Ollama 0.24's engine does for the same model, measured:
    /// no lower-casing, no accent stripping, and only the ASCII
    /// punctuation characters `!"#%&'()*,-./:;?@[\]_{}` split (symbols
    /// such as `$ + < = > ^ | ~` and non-ASCII punctuation stay inside
    /// words). Any word with an uppercase or accented letter then has
    /// no piece and becomes `[UNK]`. Only for staying consistent with a
    /// vector store Ollama built.
    Ollama,
}

impl WordPiece {
    pub fn from_gguf(gguf: &GgufFile) -> Result<Self, LoadError> {
        let tokens_val = gguf
            .metadata("tokenizer.ggml.tokens")
            .ok_or(LoadError::MissingMetadata("tokenizer.ggml.tokens"))?;
        let tokens = helpers::string_array(tokens_val, "tokenizer.ggml.tokens")?;
        let id = |key: &str, default: u32| gguf.metadata_u32(key).unwrap_or(default);
        Ok(Self::from_tokens(
            tokens,
            id("tokenizer.ggml.unknown_token_id", 100),
            id("tokenizer.ggml.cls_token_id", 101),
            id("tokenizer.ggml.seperator_token_id", 102),
            id("tokenizer.ggml.padding_token_id", 0),
        ))
    }

    /// Build from a vocab list and the special ids. Exposed for tests and
    /// embedding hosts.
    ///
    /// Two spellings of the same vocab are accepted. Hugging Face style
    /// writes word-initial pieces bare and continuations as `##piece`.
    /// GGUF conversions of BERT models write SentencePiece style instead:
    /// word-initial pieces as `▁piece` and continuations bare. Both are
    /// normalised to the `##` form for lookup, and [`WordPiece::decode`]
    /// reads back through the same table.
    pub fn from_tokens(tokens: Vec<String>, unk: u32, cls: u32, sep: u32, pad: u32) -> Self {
        let spm_style = tokens.iter().any(|t| t.starts_with('▁'));
        let vocab = tokens
            .iter()
            .enumerate()
            .map(|(i, t)| (canonical(t, spm_style), i as u32))
            .collect();
        let tokens = tokens.iter().map(|t| canonical(t, spm_style)).collect();
        Self {
            vocab,
            tokens,
            unk,
            cls,
            sep,
            pad,
            normalization: Normalization::Uncased,
        }
    }

    pub fn vocab_size(&self) -> usize {
        self.tokens.len()
    }
    pub fn unk_token_id(&self) -> u32 {
        self.unk
    }
    pub fn cls_token_id(&self) -> u32 {
        self.cls
    }
    pub fn sep_token_id(&self) -> u32 {
        self.sep
    }
    pub fn pad_token_id(&self) -> u32 {
        self.pad
    }
    pub fn token(&self, id: u32) -> Option<&str> {
        self.tokens.get(id as usize).map(String::as_str)
    }
    pub fn id(&self, token: &str) -> Option<u32> {
        self.vocab.get(token).copied()
    }

    /// WordPiece ids for `text`, without `[CLS]` / `[SEP]`.
    pub fn encode(&self, text: &str) -> Vec<u32> {
        let mut out = Vec::new();
        for word in basic_tokenize_with(text, self.normalization) {
            self.wordpiece(&word, &mut out);
        }
        out
    }

    pub fn set_normalization(&mut self, mode: Normalization) {
        self.normalization = mode;
    }

    pub fn normalization(&self) -> Normalization {
        self.normalization
    }

    /// Ids with the `[CLS] … [SEP]` framing a BERT encoder expects.
    pub fn encode_with_specials(&self, text: &str) -> Vec<u32> {
        let mut ids = Vec::with_capacity(8);
        ids.push(self.cls);
        ids.extend(self.encode(text));
        ids.push(self.sep);
        ids
    }

    fn wordpiece(&self, word: &str, out: &mut Vec<u32>) {
        let chars: Vec<char> = word.chars().collect();
        if chars.len() > MAX_WORD_CHARS {
            out.push(self.unk);
            return;
        }
        let mut pieces = Vec::new();
        let mut start = 0;
        while start < chars.len() {
            let mut end = chars.len();
            let mut found = None;
            while start < end {
                let mut piece: String = chars[start..end].iter().collect();
                if start > 0 {
                    piece.insert_str(0, "##");
                }
                if let Some(&id) = self.vocab.get(&piece) {
                    found = Some(id);
                    break;
                }
                end -= 1;
            }
            match found {
                Some(id) => {
                    pieces.push(id);
                    start = end;
                }
                None => {
                    out.push(self.unk);
                    return;
                }
            }
        }
        out.extend(pieces);
    }

    /// Human-readable text: pieces joined by spaces, `##` continuations
    /// glued to the previous piece, specials dropped.
    pub fn decode(&self, ids: &[u32]) -> String {
        let mut s = String::new();
        for &id in ids {
            if id == self.cls || id == self.sep || id == self.pad {
                continue;
            }
            let piece = self.token(id).unwrap_or("[UNK]");
            if let Some(cont) = piece.strip_prefix("##") {
                s.push_str(cont);
            } else {
                if !s.is_empty() {
                    s.push(' ');
                }
                s.push_str(piece);
            }
        }
        s
    }
}

/// The `##`-style spelling of a vocab entry. Special tokens (`[CLS]`,
/// `[unused7]`, …) are left alone in both styles.
fn canonical(token: &str, spm_style: bool) -> String {
    if !spm_style {
        return token.to_string();
    }
    if let Some(rest) = token.strip_prefix('▁') {
        rest.to_string()
    } else if token.starts_with('[') && token.ends_with(']') {
        token.to_string()
    } else {
        format!("##{token}")
    }
}

/// BERT's uncased basic tokenizer: words and single punctuation marks.
pub fn basic_tokenize(text: &str) -> Vec<String> {
    basic_tokenize_with(text, Normalization::Uncased)
}

/// [`basic_tokenize`] under a chosen [`Normalization`].
pub fn basic_tokenize_with(text: &str, mode: Normalization) -> Vec<String> {
    let mut cleaned = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if c == '\0' || c == '\u{FFFD}' || (c.is_control() && !c.is_whitespace()) {
            continue;
        }
        if is_cjk(c) {
            cleaned.push(' ');
            cleaned.push(c);
            cleaned.push(' ');
        } else if c.is_whitespace() {
            cleaned.push(' ');
        } else {
            cleaned.push(c);
        }
    }
    let mut words = Vec::new();
    for raw in cleaned.split_whitespace() {
        let mut current = String::new();
        for c in raw.chars() {
            let (_, cased): (char, Vec<char>) = match mode {
                Normalization::Uncased => {
                    let c = strip_accent(c);
                    (c, c.to_lowercase().collect())
                }
                Normalization::Ollama => (c, vec![c]),
            };
            for lc in cased {
                let punct = match mode {
                    Normalization::Uncased => is_punctuation(lc),
                    Normalization::Ollama => is_ascii_punctuation_only(lc),
                };
                if punct {
                    if !current.is_empty() {
                        words.push(std::mem::take(&mut current));
                    }
                    words.push(lc.to_string());
                } else if !is_combining_mark(lc) {
                    current.push(lc);
                }
            }
        }
        if !current.is_empty() {
            words.push(current);
        }
    }
    words
}

/// CJK Unified Ideographs and their extensions, per BERT's `_is_chinese_char`.
fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF
            | 0x3400..=0x4DBF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
            | 0xF900..=0xFAFF
            | 0x2F800..=0x2FA1F
    )
}

/// The ASCII characters of Unicode category P (punctuation proper):
/// what Ollama's tokenizer splits, symbols excluded.
fn is_ascii_punctuation_only(c: char) -> bool {
    matches!(
        c,
        '!' | '"'
            | '#'
            | '%'
            | '&'
            | '\''
            | '('
            | ')'
            | '*'
            | ','
            | '-'
            | '.'
            | '/'
            | ':'
            | ';'
            | '?'
            | '@'
            | '['
            | '\\'
            | ']'
            | '_'
            | '{'
            | '}'
    )
}

/// ASCII punctuation plus the general Unicode punctuation blocks. BERT
/// treats every non-alphanumeric ASCII character as punctuation.
fn is_punctuation(c: char) -> bool {
    let u = c as u32;
    matches!(u, 33..=47 | 58..=64 | 91..=96 | 123..=126)
        || matches!(
            u,
            0x00A1..=0x00BF | 0x2000..=0x206F | 0x2E00..=0x2E7F | 0x3000..=0x303F | 0xFF00..=0xFF0F | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65
        )
}

/// Combining diacritical marks (dropped after decomposition-by-table).
fn is_combining_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// Base letter for accented Latin characters (Latin-1 Supplement and
/// Latin Extended-A); everything else is returned unchanged.
fn strip_accent(c: char) -> char {
    const TABLE: &[(char, char)] = &[
        ('À', 'A'),
        ('Á', 'A'),
        ('Â', 'A'),
        ('Ã', 'A'),
        ('Ä', 'A'),
        ('Å', 'A'),
        ('Ç', 'C'),
        ('È', 'E'),
        ('É', 'E'),
        ('Ê', 'E'),
        ('Ë', 'E'),
        ('Ì', 'I'),
        ('Í', 'I'),
        ('Î', 'I'),
        ('Ï', 'I'),
        ('Ñ', 'N'),
        ('Ò', 'O'),
        ('Ó', 'O'),
        ('Ô', 'O'),
        ('Õ', 'O'),
        ('Ö', 'O'),
        ('Ù', 'U'),
        ('Ú', 'U'),
        ('Û', 'U'),
        ('Ü', 'U'),
        ('Ý', 'Y'),
        ('à', 'a'),
        ('á', 'a'),
        ('â', 'a'),
        ('ã', 'a'),
        ('ä', 'a'),
        ('å', 'a'),
        ('ç', 'c'),
        ('è', 'e'),
        ('é', 'e'),
        ('ê', 'e'),
        ('ë', 'e'),
        ('ì', 'i'),
        ('í', 'i'),
        ('î', 'i'),
        ('ï', 'i'),
        ('ñ', 'n'),
        ('ò', 'o'),
        ('ó', 'o'),
        ('ô', 'o'),
        ('õ', 'o'),
        ('ö', 'o'),
        ('ù', 'u'),
        ('ú', 'u'),
        ('û', 'u'),
        ('ü', 'u'),
        ('ý', 'y'),
        ('ÿ', 'y'),
        ('Ā', 'A'),
        ('ā', 'a'),
        ('Ă', 'A'),
        ('ă', 'a'),
        ('Ą', 'A'),
        ('ą', 'a'),
        ('Ć', 'C'),
        ('ć', 'c'),
        ('Ĉ', 'C'),
        ('ĉ', 'c'),
        ('Ċ', 'C'),
        ('ċ', 'c'),
        ('Č', 'C'),
        ('č', 'c'),
        ('Ď', 'D'),
        ('ď', 'd'),
        ('Ē', 'E'),
        ('ē', 'e'),
        ('Ĕ', 'E'),
        ('ĕ', 'e'),
        ('Ė', 'E'),
        ('ė', 'e'),
        ('Ę', 'E'),
        ('ę', 'e'),
        ('Ě', 'E'),
        ('ě', 'e'),
        ('Ĝ', 'G'),
        ('ĝ', 'g'),
        ('Ğ', 'G'),
        ('ğ', 'g'),
        ('Ġ', 'G'),
        ('ġ', 'g'),
        ('Ģ', 'G'),
        ('ģ', 'g'),
        ('Ĥ', 'H'),
        ('ĥ', 'h'),
        ('Ĩ', 'I'),
        ('ĩ', 'i'),
        ('Ī', 'I'),
        ('ī', 'i'),
        ('Ĭ', 'I'),
        ('ĭ', 'i'),
        ('Į', 'I'),
        ('į', 'i'),
        ('İ', 'I'),
        ('Ĵ', 'J'),
        ('ĵ', 'j'),
        ('Ķ', 'K'),
        ('ķ', 'k'),
        ('Ĺ', 'L'),
        ('ĺ', 'l'),
        ('Ļ', 'L'),
        ('ļ', 'l'),
        ('Ľ', 'L'),
        ('ľ', 'l'),
        ('Ń', 'N'),
        ('ń', 'n'),
        ('Ņ', 'N'),
        ('ņ', 'n'),
        ('Ň', 'N'),
        ('ň', 'n'),
        ('Ō', 'O'),
        ('ō', 'o'),
        ('Ŏ', 'O'),
        ('ŏ', 'o'),
        ('Ő', 'O'),
        ('ő', 'o'),
        ('Ŕ', 'R'),
        ('ŕ', 'r'),
        ('Ŗ', 'R'),
        ('ŗ', 'r'),
        ('Ř', 'R'),
        ('ř', 'r'),
        ('Ś', 'S'),
        ('ś', 's'),
        ('Ŝ', 'S'),
        ('ŝ', 's'),
        ('Ş', 'S'),
        ('ş', 's'),
        ('Š', 'S'),
        ('š', 's'),
        ('Ţ', 'T'),
        ('ţ', 't'),
        ('Ť', 'T'),
        ('ť', 't'),
        ('Ũ', 'U'),
        ('ũ', 'u'),
        ('Ū', 'U'),
        ('ū', 'u'),
        ('Ŭ', 'U'),
        ('ŭ', 'u'),
        ('Ů', 'U'),
        ('ů', 'u'),
        ('Ű', 'U'),
        ('ű', 'u'),
        ('Ų', 'U'),
        ('ų', 'u'),
        ('Ŵ', 'W'),
        ('ŵ', 'w'),
        ('Ŷ', 'Y'),
        ('ŷ', 'y'),
        ('Ÿ', 'Y'),
        ('Ź', 'Z'),
        ('ź', 'z'),
        ('Ż', 'Z'),
        ('ż', 'z'),
        ('Ž', 'Z'),
        ('ž', 'z'),
    ];
    match TABLE.binary_search_by_key(&c, |&(k, _)| k) {
        Ok(i) => TABLE[i].1,
        Err(_) => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wp(vocab: &[&str]) -> WordPiece {
        WordPiece::from_tokens(vocab.iter().map(|s| s.to_string()).collect(), 0, 1, 2, 3)
    }

    #[test]
    fn basic_tokenizer_lowercases_splits_punctuation_and_isolates_cjk() {
        assert_eq!(
            basic_tokenize("Hello, World!"),
            ["hello", ",", "world", "!"]
        );
        assert_eq!(basic_tokenize("  a\tb\nc  "), ["a", "b", "c"]);
        assert_eq!(basic_tokenize("Ünïcödé"), ["unicode"]);
        assert_eq!(basic_tokenize("東京tower"), ["東", "京", "tower"]);
        assert_eq!(basic_tokenize("x\u{0}y\u{FFFD}z"), ["xyz"]);
        assert_eq!(basic_tokenize("3.14"), ["3", ".", "14"]);
    }

    #[test]
    fn wordpiece_greedy_longest_match_with_continuations() {
        let t = wp(&[
            "[UNK]", "[CLS]", "[SEP]", "[PAD]", "play", "##ing", "##ed", "un", "##want", "hello",
            "world",
        ]);
        assert_eq!(t.encode("playing"), [4, 5]);
        assert_eq!(t.encode("played hello"), [4, 6, 9]);
        assert_eq!(t.encode("unwanted"), [7, 8, 6]);
    }

    #[test]
    fn ollama_normalization_keeps_case_accents_and_symbols() {
        use Normalization::*;
        assert_eq!(
            basic_tokenize_with("Hello World", Ollama),
            ["Hello", "World"]
        );
        assert_eq!(
            basic_tokenize_with("Hello World", Uncased),
            ["hello", "world"]
        );
        assert_eq!(basic_tokenize_with("café naïve", Ollama), ["café", "naïve"]);
        assert_eq!(basic_tokenize_with("café", Uncased), ["cafe"]);
        // Symbols stay inside words; punctuation proper splits.
        assert_eq!(
            basic_tokenize_with("$120m a+b x,y", Ollama),
            ["$120m", "a+b", "x", ",", "y"]
        );
        assert_eq!(
            basic_tokenize_with("$120m a+b", Uncased),
            ["$", "120m", "a", "+", "b"]
        );
        // Non-ASCII punctuation is not split; CJK still is.
        assert_eq!(
            basic_tokenize_with("ab–cd 東京", Ollama),
            ["ab–cd", "東", "京"]
        );
    }

    #[test]
    fn wordpiece_segments_fully_or_falls_back_to_unk() {
        let t = wp(&[
            "[UNK]", "[CLS]", "[SEP]", "[PAD]", "un", "##want", "##ed", "zzz",
        ]);
        assert_eq!(t.encode("unwanted"), [4, 5, 6]);
        assert_eq!(t.encode("unwantable"), [0]);
        let long = "a".repeat(101);
        assert_eq!(t.encode(&long), [0]);
        assert_eq!(t.encode_with_specials("zzz"), [1, 7, 2]);
    }

    #[test]
    fn spm_style_vocab_is_normalised() {
        let t = WordPiece::from_tokens(
            [
                "[PAD]", "[UNK]", "[CLS]", "[SEP]", "▁hello", "▁play", "ing", "▁!",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            1,
            2,
            3,
            0,
        );
        assert_eq!(t.encode("hello playing!"), [4, 5, 6, 7]);
        assert_eq!(t.id("##ing"), Some(6));
        assert_eq!(t.decode(&[2, 4, 5, 6, 7, 3]), "hello playing !");
    }

    #[test]
    fn decode_glues_continuations_and_drops_specials() {
        let t = wp(&["[UNK]", "[CLS]", "[SEP]", "[PAD]", "play", "##ing", "!"]);
        assert_eq!(t.decode(&[1, 4, 5, 6, 2]), "playing !");
    }

    #[test]
    fn accent_table_is_sorted_for_binary_search() {
        let mut prev = '\0';
        for c in "ÀÁÂÃÄÅÇÈÉÊËÌÍÎÏÑÒÓÔÕÖÙÚÛÜÝàáâãäåçèéêëìíîïñòóôõöùúûüýÿ".chars()
        {
            assert!(c > prev, "{c} out of order");
            prev = c;
            assert_ne!(strip_accent(c), c, "{c} should strip");
        }
        assert_eq!(strip_accent('ß'), 'ß');
    }
}
