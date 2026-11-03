//! Incremental JSON validity checker for constrained decoding.
//!
//! `format: "json"` on the wire means the reply must parse as a JSON
//! object. Instead of hoping the model complies, the sampler asks this
//! validator, for each candidate token in probability order, whether
//! appending the token's bytes keeps the output a valid *prefix* of a
//! JSON object, and takes the first one that does. Once the top-level
//! object closes, [`JsonValidator::is_complete`] turns true and the
//! generation loop ends the reply as if the model had emitted EOS.
//!
//! The checker is a byte-level pushdown automaton: a stack of open
//! containers plus a mode for the position inside the current one.
//! Byte-level matters because BPE tokens can split a multi-byte UTF-8
//! character; bytes ≥ 0x80 are accepted inside strings and rejected
//! everywhere else, which is exactly the JSON grammar. Whitespace runs
//! are capped so a model can't pad forever between tokens, and the
//! top level is restricted to an object, as ollama's grammar does.
//!
//! The struct is `Clone` on purpose: a trial append is "clone, push,
//! keep or drop", so a rejected token leaves the committed state
//! untouched. Clones are a few words plus the container stack.
//!
//! [`JsonValidator::closing`] gives, from any accepted prefix, the bytes
//! that complete it into one valid object; the generation loop uses it
//! to close the value before the token budget runs out (see
//! [`crate::OutputConstraint`]). Tokens already sent cannot be taken
//! back, so the close only ever appends: an open escape is finished, an
//! open string closed, a partial number or literal completed, a key
//! still waiting for its value given `null`, and every open container
//! closed.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frame {
    Object,
    Array,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Num {
    /// After a leading `-`: a digit must follow.
    Sign,
    /// After a leading `0`: only `.`, `e`/`E`, or a terminator.
    Zero,
    /// In the integer digits.
    Int,
    /// After `.`: a digit must follow.
    Dot,
    /// In the fraction digits.
    Frac,
    /// After `e`/`E`: `+`, `-`, or a digit.
    Exp,
    /// After the exponent sign: a digit must follow.
    ExpSign,
    /// In the exponent digits.
    ExpDigits,
}

impl Num {
    /// Whether the number can legally end here.
    fn terminable(self) -> bool {
        matches!(self, Num::Zero | Num::Int | Num::Frac | Num::ExpDigits)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Esc {
    None,
    /// Just saw a backslash.
    Backslash,
    /// Inside `\uXXXX`: `left` hex digits still owed, `val` the ones
    /// read so far, `low` when this escape is the low half of a
    /// surrogate pair (it must land in `DC00..=DFFF`).
    Unicode {
        left: u8,
        val: u16,
        low: bool,
    },
    /// A high-surrogate escape (`\uD800..=\uDBFF`) just ended: its low
    /// half must follow, starting with `\`. A lone surrogate is legal
    /// in the JSON grammar but is not a character, and strict parsers
    /// (serde_json among them) refuse it.
    LowBackslash,
    /// The low half's `\` is in; `u` must follow.
    LowU,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Before the top-level `{`.
    Start,
    /// Expecting any value (after `,` in an array, or `:`).
    Value,
    /// After `[`: a value or `]`.
    ValueOrEnd,
    /// After `{`: a key string or `}`.
    KeyOrEnd,
    /// After `,` inside an object: a key string.
    Key,
    /// After a key: `:`.
    Colon,
    /// After a complete value inside a container: `,` or the closer.
    AfterValue,
    /// Inside a string; `key` tells where its end leads.
    Str { esc: Esc, key: bool },
    /// Inside a number.
    Num(Num),
    /// Inside `true` / `false` / `null`, `pos` bytes matched so far.
    Lit { word: &'static [u8], pos: u8 },
    /// The top-level object closed; nothing more is accepted.
    End,
}

/// Where a whitespace run stands in llama.cpp's `space` rule, the one
/// whitespace a JSON-schema grammar allows between tokens
/// (`common/json-schema-to-grammar.cpp`, `SPACE_RULE`):
/// `| " " | "\n"{1,2} [ \t]{0,20}` — nothing, one space, or one or two
/// newlines and an indent of at most 20 spaces or tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Space {
    /// No whitespace since the last token.
    None,
    /// One space: the run is over.
    One,
    /// `n` newlines.
    Newlines(u8),
    /// One or two newlines and `n` spaces or tabs.
    Indent(u8),
}

impl Space {
    /// The run after byte `b` (whitespace), or `None` when the rule
    /// does not allow it.
    fn next(self, b: u8) -> Option<Space> {
        match (self, b) {
            (Space::None, b' ') => Some(Space::One),
            (Space::None, b'\n') => Some(Space::Newlines(1)),
            (Space::Newlines(1), b'\n') => Some(Space::Newlines(2)),
            (Space::Newlines(_), b' ' | b'\t') => Some(Space::Indent(1)),
            (Space::Indent(n), b' ' | b'\t') if n < 20 => Some(Space::Indent(n + 1)),
            _ => None,
        }
    }
}

/// Longest run of consecutive whitespace bytes accepted between tokens.
/// Deep pretty-printed nesting stays well under this; a model padding
/// with newlines to avoid committing to content does not.
const MAX_WS_RUN: u32 = 64;

/// Deepest container nesting accepted, the top-level object counted: past
/// it `[` and `{` are refused, so the value nests no deeper and must go
/// on with strings, numbers and closers. serde_json refuses a document
/// that nests 128 deep (its recursion limit), and the cap used to be 128,
/// so a degenerate reply could be valid JSON that the client could not
/// parse; signals saw three. Real structured output nests a handful of
/// levels: an object of lists of objects is 3. At 32 the cap never
/// touches such a reply, and the close it may owe stays short.
const MAX_DEPTH: usize = 32;

/// Most elements one array may hold: past this, `,` is refused so the
/// list must close. A model that has listed this many distinct items is
/// no longer extracting, it is inventing, and without a bound such a
/// list ran to the context limit and truncated the reply.
const MAX_ARRAY_ELEMENTS: usize = 128;

/// Longest string value or key, in bytes: past this the string must
/// close. Generous for any field a structured reply carries; a bound
/// on a model repeating itself inside quotes. It refuses the byte that
/// would start a new character, never the rest of an escape or a UTF-8
/// sequence already begun, so the string can always be closed cleanly.
const MAX_STRING_BYTES: usize = 4096;

/// What one byte did to the document, for the typed layer of
/// [`crate::schema`], which follows the value's shape from these instead
/// of parsing the bytes a second time. The validator records the events
/// of the byte it last accepted; [`JsonValidator::push_byte_events`]
/// hands them over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ev {
    /// Whitespace between tokens.
    Ws,
    /// `{` or `[` opening a value.
    Open(u8),
    /// `}` or `]` closing one.
    Close(u8),
    /// The quote opening an object key.
    KeyOpen,
    /// A raw byte inside a key (escapes as written).
    KeyByte(u8),
    /// The quote closing a key.
    KeyClose,
    Colon,
    Comma,
    /// The first byte of a string (its quote), number or literal value.
    ScalarStart(u8),
    /// Any later byte of one, a string's closing quote included.
    ScalarByte(u8),
    /// The scalar is complete: after a string's closing quote or a
    /// literal's last letter, and, for a number, on the byte after it
    /// (whose own events follow this one).
    ScalarEnd,
}

/// The events of one byte: at most a number's end and the byte's own.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Evs {
    buf: [Ev; 3],
    n: u8,
}

impl Default for Evs {
    fn default() -> Self {
        Self {
            buf: [Ev::Ws; 3],
            n: 0,
        }
    }
}

impl Evs {
    fn push(&mut self, e: Ev) {
        if (self.n as usize) < self.buf.len() {
            self.buf[self.n as usize] = e;
            self.n += 1;
        }
    }

    pub(crate) fn as_slice(&self) -> &[Ev] {
        &self.buf[..self.n as usize]
    }
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct JsonValidator {
    /// The top level may be an object (always, unless a schema says it
    /// may only be an array) and an array (only when a schema allows it).
    top_object: bool,
    top_array: bool,
    /// Events of the byte being pushed.
    ev: Evs,
    stack: Vec<Frame>,
    mode: Mode,
    ws_run: u32,
    /// Under a schema, the whitespace llama.cpp's schema grammar allows
    /// ([`Space`]): at most one space or a short newline-and-indent where
    /// it puts `space` (after `{`, `[`, `:` and `,`, between a key and its
    /// colon, before a closer), and none between a value and the comma
    /// after it. `None` in plain JSON mode, where any run up to
    /// [`MAX_WS_RUN`] is accepted between tokens. Whitespace before the
    /// top-level value is free in both (a reasoning model's newlines
    /// after `</think>`).
    space: Option<Space>,
    /// An empty container's whitespace is two `space` runs back to back
    /// in llama.cpp's grammar (`"[" space (items)? space "]"`): set once
    /// the second has begun, after which only the closer may follow.
    space_twice: bool,
    /// The key being read, raw bytes between its quotes.
    key: Vec<u8>,
    /// Bytes of the string being read (key or value).
    str_len: usize,
    /// Keys seen so far in each open object (innermost last): a
    /// repeated key is refused, since every consumer that maps the
    /// object to a struct rejects it and a model that repeats a key
    /// is usually restarting the object.
    keys: Vec<Vec<Vec<u8>>>,
    /// Open arrays (innermost last): the elements already in each and
    /// the bytes of the one being written. An element identical to an
    /// earlier one is refused at the byte that would complete it — a
    /// repeated element carries no information, and a model that
    /// repeats one is looping; without the rule a list of entities ran
    /// to the context limit and the client got half a JSON document.
    arrays: Vec<ArrayState>,
    /// Set by [`JsonValidator::relax`]: the anti-runaway rules (string
    /// length, array length, repeated elements, whitespace runs) are off
    /// and only the grammar and unique keys are enforced. A forced close
    /// runs relaxed: its bytes are fixed, and a close that completes,
    /// say, a second `1` in `[1, 1` is still valid JSON.
    relaxed: bool,
}

#[derive(Debug, Clone, Default)]
struct ArrayState {
    /// Hashes of the completed elements.
    seen: Vec<u64>,
    /// Bytes of the element in progress (leading whitespace skipped).
    cur: Vec<u8>,
}

impl ArrayState {
    fn len(&self) -> usize {
        self.seen.len()
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl Default for JsonValidator {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonValidator {
    /// A validator expecting a top-level object, optionally preceded by
    /// whitespace.
    pub fn new() -> Self {
        Self {
            top_object: true,
            top_array: false,
            ev: Evs::default(),
            stack: Vec::new(),
            mode: Mode::Start,
            ws_run: 0,
            space: None,
            space_twice: false,
            key: Vec::new(),
            str_len: 0,
            keys: Vec::new(),
            arrays: Vec::new(),
            relaxed: false,
        }
    }

    /// A validator for a schema's value: the top level may be an object,
    /// an array, or either (the schema decides; plain JSON mode is
    /// object-only), at least one allowed; whitespace between tokens as
    /// llama.cpp's schema grammar allows it ([`Space`]).
    pub(crate) fn with_top(object: bool, array: bool) -> Self {
        debug_assert!(object || array);
        Self {
            top_object: object,
            top_array: array,
            space: Some(Space::None),
            ..Self::new()
        }
    }

    /// Under a schema's whitespace rule ([`Space`]), the closer that is
    /// now the only byte that may follow: whitespace after a value
    /// (llama.cpp's grammar has none before a comma), or a second run in
    /// an empty container. `None` when anything else may still come.
    /// [`crate::schema::SchemaValidator`] takes such whitespace only
    /// where the schema lets the container close, so the rule never
    /// leaves a reply with no way on (a required key still missing).
    pub(crate) fn only_closer_next(&self) -> Option<u8> {
        let run = self.space?;
        let committed = (self.mode == Mode::AfterValue && run != Space::None) || self.space_twice;
        if !committed {
            return None;
        }
        match self.stack.last()? {
            Frame::Object => Some(b'}'),
            Frame::Array => Some(b']'),
        }
    }

    /// Turn off the anti-runaway rules for the rest of the value (see
    /// the `relaxed` field). Used once the value is being force-closed.
    pub fn relax(&mut self) {
        self.relaxed = true;
    }

    /// Feed one byte and return what it did ([`Ev`]); `None` when the
    /// byte is refused (the validator is then in an unspecified state,
    /// as after a refused [`push`](Self::push)).
    pub(crate) fn push_byte_events(&mut self, b: u8) -> Option<Evs> {
        self.push_byte(b).then_some(self.ev)
    }

    /// The bytes that, appended to what has been pushed, complete one
    /// valid JSON object; empty once it is complete. Every byte is
    /// ASCII, and pushing the sequence onto a relaxed copy of this
    /// validator is accepted and leaves it complete.
    ///
    /// In order: a pending escape is finished (`\\` after a lone
    /// backslash, padding for a partial `\uXXXX`, a `\uDC00` low half
    /// after a high surrogate); an open string is closed; a partial
    /// number gets the digit it is owed and a partial literal its
    /// remaining letters; a key without a value gets `:null`; a key made
    /// necessary by a trailing `,` is `""` with `null`; then each open
    /// container is closed, innermost first.
    ///
    /// Why `null` and not "drop the key": the key's bytes have already
    /// been sent, and the close can only append. `null` is the value
    /// that claims least. A key the close would complete as a repeat of
    /// one already in its object gets `_` appended until it is unique,
    /// since repeated keys fail most consumers that map to a struct.
    pub fn closing(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self.mode {
            Mode::Start => {
                out.extend_from_slice(if self.top_object { b"{}" } else { b"[]" });
                return out;
            }
            Mode::End => return out,
            Mode::Value => out.extend_from_slice(b"null"),
            Mode::ValueOrEnd | Mode::KeyOrEnd | Mode::AfterValue => {}
            Mode::Key => {
                out.push(b'"');
                self.close_key(Vec::new(), &mut out);
            }
            Mode::Colon => out.extend_from_slice(b":null"),
            Mode::Str { esc, key } => {
                let at = out.len();
                finish_escape(esc, &mut out);
                if key {
                    let mut name = self.key.clone();
                    name.extend_from_slice(&out[at..]);
                    self.close_key(name, &mut out);
                } else {
                    out.push(b'"');
                }
            }
            Mode::Num(n) => {
                if !n.terminable() {
                    out.push(b'0');
                }
            }
            Mode::Lit { word, pos } => out.extend_from_slice(&word[pos as usize..]),
        }
        for frame in self.stack.iter().rev() {
            out.push(match frame {
                Frame::Object => b'}',
                Frame::Array => b']',
            });
        }
        out
    }

    /// Finish a key whose raw bytes so far are `name` (its opening quote
    /// already written): suffix it until it is unique in its object,
    /// close the quote, give it `null`.
    fn close_key(&self, mut name: Vec<u8>, out: &mut Vec<u8>) {
        if let Some(seen) = self.keys.last() {
            while seen.contains(&name) {
                name.push(b'_');
                out.push(b'_');
            }
        }
        out.extend_from_slice(b"\":null");
    }

    /// True once the top-level object has closed. The generation loop
    /// treats this like EOS.
    pub fn is_complete(&self) -> bool {
        self.mode == Mode::End
    }

    /// Feed bytes. `false` means some byte made the text an invalid
    /// JSON prefix; the validator is then in an unspecified state and
    /// the caller should discard it (use a clone for trial appends).
    pub fn push(&mut self, bytes: &[u8]) -> bool {
        bytes.iter().all(|&b| self.push_byte(b))
    }

    /// Whether appending `bytes` keeps the text a valid prefix, without
    /// changing this validator.
    pub fn accepts(&self, bytes: &[u8]) -> bool {
        let mut trial = self.clone();
        trial.push(bytes)
    }

    fn push_byte(&mut self, b: u8) -> bool {
        self.ev = Evs::default();
        for a in &mut self.arrays {
            if !(a.cur.is_empty() && is_ws(b)) {
                a.cur.push(b);
            }
        }
        self.step(b)
    }

    /// One byte of the automaton, after the open arrays have recorded it.
    fn step(&mut self, b: u8) -> bool {
        // Strings and numbers see whitespace as content / terminator;
        // everything else treats it as padding.
        let structural = !matches!(
            self.mode,
            Mode::Str { .. } | Mode::Num(_) | Mode::Lit { .. }
        );
        if structural {
            if is_ws(b) {
                self.ws_run += 1;
                self.ev.push(Ev::Ws);
                if let Some(run) = self.space.filter(|_| self.mode != Mode::Start) {
                    let empty = matches!(self.mode, Mode::KeyOrEnd | Mode::ValueOrEnd);
                    match run.next(b) {
                        Some(next) => self.space = Some(next),
                        // A second run, in a container still empty.
                        None if empty && !self.space_twice => {
                            match Space::None.next(b) {
                                Some(next) => self.space = Some(next),
                                None => return false,
                            }
                            self.space_twice = true;
                        }
                        None => return false,
                    }
                }
                return (self.relaxed || self.ws_run <= MAX_WS_RUN) && self.mode != Mode::End;
            }
            if let Some(run) = self.space.as_mut() {
                // llama.cpp's grammar has no `space` between a value and
                // the comma after it (only before a closer), and two runs
                // only where nothing comes between them.
                if *run != Space::None && self.mode == Mode::AfterValue && b == b',' {
                    return false;
                }
                if self.space_twice && !matches!(b, b'}' | b']') {
                    return false;
                }
                *run = Space::None;
                self.space_twice = false;
            }
            self.ws_run = 0;
        }
        match self.mode {
            Mode::Start => match b {
                b'{' if self.top_object => self.open(Frame::Object),
                b'[' if self.top_array => self.open(Frame::Array),
                _ => false,
            },
            Mode::Value => self.begin_value(b),
            Mode::ValueOrEnd => {
                if b == b']' {
                    self.close(Frame::Array)
                } else {
                    self.begin_value(b)
                }
            }
            Mode::KeyOrEnd => match b {
                b'"' => self.open_key(),
                b'}' => self.close(Frame::Object),
                _ => false,
            },
            Mode::Key => {
                if b == b'"' {
                    self.open_key()
                } else {
                    false
                }
            }
            Mode::Colon => {
                if b == b':' {
                    self.ev.push(Ev::Colon);
                    self.mode = Mode::Value;
                    true
                } else {
                    false
                }
            }
            Mode::AfterValue => self.after_value(b),
            Mode::Str { esc, key } => self.in_string(b, esc, key),
            Mode::Num(state) => self.in_number(b, state),
            Mode::Lit { word, pos } => {
                let pos = pos as usize;
                if word.get(pos) != Some(&b) {
                    return false;
                }
                self.ev.push(Ev::ScalarByte(b));
                if pos + 1 == word.len() {
                    self.ev.push(Ev::ScalarEnd);
                    return self.value_done();
                } else {
                    self.mode = Mode::Lit {
                        word,
                        pos: pos as u8 + 1,
                    };
                }
                true
            }
            Mode::End => false,
        }
    }

    fn open_key(&mut self) -> bool {
        self.ev.push(Ev::KeyOpen);
        self.key.clear();
        self.str_len = 0;
        self.mode = Mode::Str {
            esc: Esc::None,
            key: true,
        };
        true
    }

    fn begin_value(&mut self, b: u8) -> bool {
        if !matches!(b, b'{' | b'[') {
            self.ev.push(Ev::ScalarStart(b));
        }
        match b {
            b'{' => self.open(Frame::Object),
            b'[' => self.open(Frame::Array),
            b'"' => {
                self.str_len = 0;
                self.mode = Mode::Str {
                    esc: Esc::None,
                    key: false,
                };
                true
            }
            b'-' => {
                self.mode = Mode::Num(Num::Sign);
                true
            }
            b'0' => {
                self.mode = Mode::Num(Num::Zero);
                true
            }
            b'1'..=b'9' => {
                self.mode = Mode::Num(Num::Int);
                true
            }
            b't' => self.literal(b"true"),
            b'f' => self.literal(b"false"),
            b'n' => self.literal(b"null"),
            _ => false,
        }
    }

    fn literal(&mut self, word: &'static [u8]) -> bool {
        self.mode = Mode::Lit { word, pos: 1 };
        true
    }

    fn open(&mut self, frame: Frame) -> bool {
        if self.stack.len() >= MAX_DEPTH {
            return false;
        }
        self.ev.push(Ev::Open(match frame {
            Frame::Object => b'{',
            Frame::Array => b'[',
        }));
        self.stack.push(frame);
        self.mode = match frame {
            Frame::Object => {
                self.keys.push(Vec::new());
                Mode::KeyOrEnd
            }
            Frame::Array => {
                self.arrays.push(ArrayState::default());
                Mode::ValueOrEnd
            }
        };
        true
    }

    fn close(&mut self, frame: Frame) -> bool {
        if self.stack.pop() != Some(frame) {
            return false;
        }
        self.ev.push(Ev::Close(match frame {
            Frame::Object => b'}',
            Frame::Array => b']',
        }));
        match frame {
            Frame::Object => {
                self.keys.pop();
            }
            Frame::Array => {
                self.arrays.pop();
            }
        }
        self.value_done()
    }

    /// A complete value just ended; move to whatever the container
    /// expects. Inside an array the element is checked against the
    /// ones before it; `false` refuses the byte that completed a repeat.
    fn value_done(&mut self) -> bool {
        if self.stack.last() == Some(&Frame::Array) {
            let a = self.arrays.last_mut().expect("array state");
            // The terminator of a number (`,` / `]`) is already in `cur`.
            let mut end = a.cur.len();
            while end > 0 && (is_ws(a.cur[end - 1]) || matches!(a.cur[end - 1], b',' | b']')) {
                end -= 1;
            }
            let h = fnv1a(&a.cur[..end]);
            if a.seen.contains(&h) && !self.relaxed {
                return false;
            }
            a.seen.push(h);
        }
        self.mode = if self.stack.is_empty() {
            Mode::End
        } else {
            Mode::AfterValue
        };
        true
    }

    fn after_value(&mut self, b: u8) -> bool {
        match (self.stack.last(), b) {
            (Some(Frame::Object), b',') => {
                self.ev.push(Ev::Comma);
                self.mode = Mode::Key;
                true
            }
            (Some(Frame::Object), b'}') => self.close(Frame::Object),
            (Some(Frame::Array), b',') => {
                let Some(a) = self.arrays.last_mut() else {
                    return false;
                };
                if a.len() >= MAX_ARRAY_ELEMENTS && !self.relaxed {
                    return false;
                }
                a.cur.clear();
                self.ev.push(Ev::Comma);
                self.mode = Mode::Value;
                true
            }
            (Some(Frame::Array), b']') => self.close(Frame::Array),
            _ => false,
        }
    }

    fn in_string(&mut self, b: u8, esc: Esc, key: bool) -> bool {
        let closing = esc == Esc::None && b == b'"';
        if !closing {
            self.str_len += 1;
            // Only a byte that starts a new character counts against the
            // cap: an escape or a UTF-8 sequence already begun may finish.
            let starts_char = esc == Esc::None && !(0x80..0xc0).contains(&b);
            if starts_char && self.str_len > MAX_STRING_BYTES && !self.relaxed {
                return false;
            }
        }
        if key && !closing {
            self.key.push(b);
        }
        self.ev.push(match (key, closing) {
            (true, true) => Ev::KeyClose,
            (true, false) => Ev::KeyByte(b),
            (false, _) => Ev::ScalarByte(b),
        });
        let next = match esc {
            Esc::None => match b {
                b'"' => {
                    if key {
                        let seen = self.keys.last_mut().expect("key inside an object");
                        if seen.contains(&self.key) {
                            return false;
                        }
                        seen.push(std::mem::take(&mut self.key));
                        self.mode = Mode::Colon;
                        return true;
                    }
                    self.ev.push(Ev::ScalarEnd);
                    return self.value_done();
                }
                b'\\' => Esc::Backslash,
                0x00..=0x1f => return false,
                _ => Esc::None,
            },
            Esc::Backslash => match b {
                b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => Esc::None,
                b'u' => Esc::Unicode {
                    left: 4,
                    val: 0,
                    low: false,
                },
                _ => return false,
            },
            Esc::LowBackslash => match b {
                b'\\' => Esc::LowU,
                _ => return false,
            },
            Esc::LowU => match b {
                b'u' => Esc::Unicode {
                    left: 4,
                    val: 0,
                    low: true,
                },
                _ => return false,
            },
            Esc::Unicode { left, val, low } => {
                let Some(d) = (b as char).to_digit(16) else {
                    return false;
                };
                let val = (val << 4) | d as u16;
                // The first two digits decide surrogacy: `DC`..`DF` opens
                // a low half, legal only right after a high one.
                let read = 5 - left;
                let low_prefix = (0xdc..=0xdf).contains(&val);
                if low && ((read == 1 && val != 0xd) || (read == 2 && !low_prefix)) {
                    return false;
                }
                if !low && read == 2 && low_prefix {
                    return false;
                }
                if left > 1 {
                    Esc::Unicode {
                        left: left - 1,
                        val,
                        low,
                    }
                } else if !low && (0xd800..0xdc00).contains(&val) {
                    Esc::LowBackslash
                } else {
                    Esc::None
                }
            }
        };
        self.mode = Mode::Str { esc: next, key };
        true
    }

    fn in_number(&mut self, b: u8, state: Num) -> bool {
        let next = match (state, b) {
            (Num::Sign, b'0') => Num::Zero,
            (Num::Sign, b'1'..=b'9') => Num::Int,
            (Num::Int, b'0'..=b'9') => Num::Int,
            (Num::Zero | Num::Int, b'.') => Num::Dot,
            (Num::Zero | Num::Int | Num::Frac, b'e' | b'E') => Num::Exp,
            (Num::Dot | Num::Frac, b'0'..=b'9') => Num::Frac,
            (Num::Exp, b'+' | b'-') => Num::ExpSign,
            (Num::Exp | Num::ExpSign | Num::ExpDigits, b'0'..=b'9') => Num::ExpDigits,
            _ => {
                // Anything else ends the number, which must be complete
                // and must be followed by something a value may be
                // followed by.
                if !state.terminable() {
                    return false;
                }
                self.ev.push(Ev::ScalarEnd);
                if !self.value_done() {
                    return false;
                }
                return self.step(b);
            }
        };
        self.ev.push(Ev::ScalarByte(b));
        self.mode = Mode::Num(next);
        true
    }
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Append the bytes that finish a pending string escape (nothing when
/// none is pending). A lone backslash becomes `\\`, which decodes to
/// the backslash the model wrote. A partial `\uXXXX` is zero-padded,
/// except that padding which would spell U+0000 (some stores refuse
/// it) spells a space instead, or a tab when three zeros are already
/// in. A partial low half is padded into `DC00..=DFFF`, and a high
/// surrogate, whether complete or produced by the padding, gets
/// `\uDC00` after it.
fn finish_escape(esc: Esc, out: &mut Vec<u8>) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    match esc {
        Esc::None => {}
        Esc::Backslash => out.push(b'\\'),
        Esc::LowBackslash => out.extend_from_slice(b"\\udc00"),
        Esc::LowU => out.extend_from_slice(b"udc00"),
        Esc::Unicode { left, val, low } => {
            let left = left as u32;
            let read = 4 - left;
            let shift = 4 * left;
            let mut full = (val as u32) << shift;
            if low {
                // At most `D` and one of `C`..`F` are in: fill toward DC00.
                full |= 0xdc00 & ((1u32 << shift) - 1);
            } else if full == 0 {
                full = if read <= 2 { 0x20 } else { 0x09 };
            }
            for i in (0..left).rev() {
                out.push(HEX[((full >> (4 * i)) & 0xf) as usize]);
            }
            if !low && (0xd800..0xdc00).contains(&full) {
                out.extend_from_slice(b"\\udc00");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepts_whole(text: &str) -> (bool, bool) {
        let mut v = JsonValidator::new();
        let ok = v.push(text.as_bytes());
        (ok, v.is_complete())
    }

    #[test]
    fn complete_objects_are_accepted_and_complete() {
        for text in [
            "{}",
            r#"{"a":1}"#,
            r#"  {"a": [1, 2.5, -3e+2, true, false, null, "x"], "b": {"c": {}}}"#,
            "{\n  \"key\": \"va\\\"lue\\n\\u00e9\"\n}",
            r#"{"nested":[[],[{}],[[1]]]}"#,
            "{\"é\": \"日本語\"}",
        ] {
            assert_eq!(accepts_whole(text), (true, true), "{text}");
        }
    }

    #[test]
    fn prefixes_are_accepted_but_incomplete() {
        for text in [
            "",
            "  ",
            "{",
            r#"{"a"#,
            r#"{"a":"#,
            r#"{"a": -"#,
            r#"{"a": 1.5e"#,
            r#"{"a": tru"#,
            r#"{"a": "\u00"#,
            r#"{"a": [1,"#,
            r#"{"a": {"b": 1}"#,
        ] {
            assert_eq!(accepts_whole(text), (true, false), "{text:?}");
        }
    }

    #[test]
    fn invalid_prefixes_are_rejected() {
        for text in [
            "[",       // top level must be an object
            "x",       // not a value
            "{a",      // unquoted key
            "{\"a\"}", // key without value
            "{\"a\":}",
            "{\"a\":1,}",   // trailing comma
            "{\"a\":[1,]}", // trailing comma in an array
            "{\"a\":[,]}",
            "{\"a\":01}",      // leading zero
            "{\"a\":1.}",      // dangling dot
            "{\"a\":-}",       // dangling sign
            "{\"a\":tru}",     // truncated literal
            "{\"a\":\"\n\"}",  // raw control char in string
            "{\"a\":\"\\x\"}", // bad escape
            "{\"a\":[1 2]}",   // missing comma
            "{\"a\":1}}",      // extra closer
            "{\"a\":1} {",     // anything after the object
            "{é",              // non-ASCII outside a string
        ] {
            let (ok, _) = accepts_whole(text);
            assert!(!ok, "{text:?} should be rejected");
        }
    }

    #[test]
    fn repeated_keys_are_rejected_per_object() {
        assert!(!accepts_whole(r#"{"entities": [], "entities": []}"#).0);
        assert!(!accepts_whole(r#"{"a": {"x": 1, "x": 2}}"#).0);
        // Same key in different objects is fine, as is a key that
        // shares a prefix.
        assert_eq!(
            accepts_whole(r#"{"a": {"x": 1}, "b": {"x": 2}, "xx": 3, "x": 4}"#),
            (true, true)
        );
        assert_eq!(
            accepts_whole(
                r#"[{"k": 1}, {"k": 2}]"#.replace('[', "{\"l\": [").replace(']', "]}").as_str()
            ),
            (true, true)
        );
        // Rejection happens at the closing quote of the repeat, so the
        // model can still pick another key.
        let mut v = JsonValidator::new();
        assert!(v.push(br#"{"entities": [], "ent"#));
        assert!(!v.accepts(br#"ities""#));
        assert!(v.accepts(br#"ries""#));
    }

    #[test]
    fn repeated_array_elements_are_rejected() {
        // Objects, strings, numbers, literals; whitespace-insensitive.
        assert!(!accepts_whole(r#"{"e": [{"n": "a", "t": "x"}, {"n": "a", "t": "x"}]}"#).0);
        assert!(!accepts_whole(r#"{"e": [{"n": "a"},   {"n": "a"}]}"#).0);
        assert!(!accepts_whole(r#"{"t": ["ai", "cloud", "ai"]}"#).0);
        assert!(!accepts_whole(r#"{"t": [1, 2, 1]}"#).0);
        assert!(!accepts_whole(r#"{"t": [true, true]}"#).0);
        // Distinct elements, the same element in different arrays, and
        // nested arrays that differ inside are all fine.
        assert_eq!(
            accepts_whole(r#"{"e": [{"n": "a"}, {"n": "b"}], "f": [{"n": "a"}]}"#),
            (true, true)
        );
        assert_eq!(
            accepts_whole(r#"{"e": [{"n": "a", "k": [1]}, {"n": "a", "k": [2]}]}"#),
            (true, true)
        );
        assert_eq!(
            accepts_whole(r#"{"e": [[1, 2], [2, 1]], "n": [1.0, 1]}"#),
            (true, true)
        );
        // An object element ending in a number hashes like any other.
        assert!(!accepts_whole(r#"{"e": [{"a": 1}, {"a": 1}]}"#).0);
        // The refusal lands on the byte completing the repeat, so the
        // model can still vary the element or close the list.
        let mut v = JsonValidator::new();
        assert!(v.push(br#"{"e": [{"n": "a"}, {"n": "a"#));
        assert!(!v.accepts(b"\"}"));
        assert!(v.accepts(b" jr\"}"));
        assert!(v.push(b" jr\"}"));
        assert!(v.accepts(b"]}"));
    }

    #[test]
    fn arrays_and_strings_are_bounded() {
        let many: String = (0..MAX_ARRAY_ELEMENTS)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(accepts_whole(&format!("{{\"a\":[{many}]}}")), (true, true));
        // One more element: the comma after the last allowed one is refused.
        assert!(!accepts_whole(&format!("{{\"a\":[{many},999]}}")).0);
        let long = "x".repeat(MAX_STRING_BYTES);
        assert_eq!(
            accepts_whole(&format!("{{\"s\":\"{long}\"}}")),
            (true, true)
        );
        assert!(!accepts_whole(&format!("{{\"s\":\"{long}y\"}}")).0);
        // The bound is per string, not cumulative.
        assert_eq!(
            accepts_whole(&format!("{{\"s\":\"{long}\",\"t\":\"{long}\"}}")),
            (true, true)
        );
    }

    #[test]
    fn trailing_whitespace_after_the_object_is_rejected() {
        let (ok, _) = accepts_whole("{} ");
        assert!(!ok);
        let (ok, _) = accepts_whole("{}\n");
        assert!(!ok);
    }

    #[test]
    fn whitespace_runs_are_capped() {
        let padded = format!("{{{}", " ".repeat(MAX_WS_RUN as usize));
        assert_eq!(accepts_whole(&padded), (true, false));
        let too_long = format!("{{{}", " ".repeat(MAX_WS_RUN as usize + 1));
        assert!(!accepts_whole(&too_long).0);
        // A non-whitespace byte resets the run.
        let split = format!("{{{}\"a\"{}:", " ".repeat(60), " ".repeat(60));
        assert_eq!(accepts_whole(&split), (true, false));
    }

    /// Under a schema, whitespace is llama.cpp's `space` rule
    /// (`| " " | "\n"{1,2} [ \t]{0,20}`) where its schema grammar puts
    /// `space`, and nowhere else: S3's conformance run found aalpaca's
    /// constraint letting the 1B write `505,  "landmarks"` (two spaces)
    /// where llama.cpp's grammar allows one. Plain JSON mode is unchanged.
    #[test]
    fn schema_whitespace_is_llama_cpp_space_rule() {
        let schema = |text: &str| {
            let mut v = JsonValidator::with_top(true, true);
            let ok = v.push(text.as_bytes());
            (ok, v.is_complete())
        };
        for text in [
            r#"{"a":1,"b":[1,2]}"#,
            r#"{"a": 1, "b": [1, 2]}"#,
            r#"{ "a" : 1, "b": 2 }"#,
            "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ]\n}",
            "{\n\n\t\"a\": \"x\"\n}",
            &format!("{{\n{}\"a\": 1}}", " ".repeat(20)),
            "{ }",
            "[ 1, 2 ]",
            // An empty container: two runs back to back.
            "{  }",
            "[ \n\n ]",
            "{\"a\": [\n  \n\n ], \"b\": {\n\n\n}}",
            // Before the top-level value: free (newlines after `</think>`).
            "\n\n  {\"a\": 1}",
        ] {
            assert_eq!(schema(text), (true, true), "{text:?}");
        }
        for text in [
            r#"{"a": 1,  "b": 2}"#,
            r#"{"a": 1 , "b": 2}"#,
            r#"{"a":  1}"#,
            r#"{"a"  : 1}"#,
            "[1 ,2]",
            "{\"a\":\t1}",
            "{\"a\": 1,\n\n\n\"b\": 2}",
            &format!("{{\n{}\"a\": 1}}", " ".repeat(21)),
            "{\"a\": 1}\n",
            // Two runs, then something other than the closer.
            "{  \"a\": 1}",
            "[ \n1]",
            "{\"a\": [   ]}",
        ] {
            assert!(!schema(text).0, "{text:?} accepted");
        }
        // Plain JSON mode keeps any run up to the cap.
        assert_eq!(accepts_whole(r#"{"a": 1 ,  "b":   2}"#), (true, true));
    }

    #[test]
    fn accepts_is_a_trial_that_leaves_state_untouched() {
        let mut v = JsonValidator::new();
        assert!(v.push(b"{\"k\": "));
        assert!(v.accepts(b"12"));
        assert!(!v.accepts(b"x"));
        assert!(v.accepts(b"\"s\"}"));
        // Still at the value position.
        assert!(v.push(b"true}"));
        assert!(v.is_complete());
    }

    #[test]
    fn multibyte_characters_split_across_pushes() {
        let text = "{\"a\":\"日\"}".as_bytes();
        let mut v = JsonValidator::new();
        for chunk in text.chunks(1) {
            assert!(v.push(chunk));
        }
        assert!(v.is_complete());
    }

    #[test]
    fn nesting_depth_is_bounded() {
        let deep = format!("{{\"a\":{}", "[".repeat(MAX_DEPTH));
        assert!(!accepts_whole(&deep).0);
        let ok = format!("{{\"a\":{}", "[".repeat(MAX_DEPTH - 1));
        assert!(accepts_whole(&ok).0);
    }

    /// The deepest value the validator accepts is one serde_json, whose
    /// recursion limit refuses 128 levels, still parses; and the close of
    /// the deepest prefix is still a valid object.
    #[test]
    fn the_deepest_accepted_value_parses_in_serde_json() {
        let deepest = format!(
            "{{\"a\":{}{}}}",
            "[".repeat(MAX_DEPTH - 1),
            "]".repeat(MAX_DEPTH - 1)
        );
        assert_eq!(accepts_whole(&deepest), (true, true));
        serde_json::from_str::<serde_json::Value>(&deepest).expect("serde_json parses it");
        // What the old cap allowed: 128 levels, refused by serde_json.
        let old = format!("{{\"a\":{}{}}}", "[".repeat(127), "]".repeat(127));
        assert!(serde_json::from_str::<serde_json::Value>(&old).is_err());
        assert!(!accepts_whole(&old).0);
        // `{` is refused at the cap just as `[` is.
        let mut v = JsonValidator::new();
        assert!(v.push(format!("{{\"a\":{}", "[".repeat(MAX_DEPTH - 1)).as_bytes()));
        assert!(!v.accepts(b"{"));
        assert!(!v.accepts(b"["));
        assert!(v.accepts(b"\"x\""));
        closed(&format!("{{\"a\":{}", "[".repeat(MAX_DEPTH - 1)));
    }

    /// Push `prefix`, append its closing sequence on a relaxed copy, and
    /// return the whole text after checking the validator agrees it is
    /// complete and serde_json parses it as an object.
    fn force_close(prefix: &[u8]) -> Vec<u8> {
        let mut v = JsonValidator::new();
        assert!(
            v.push(prefix),
            "{:?} is not an accepted prefix",
            String::from_utf8_lossy(prefix)
        );
        let close = v.closing();
        assert!(close.is_ascii());
        let mut relaxed = v.clone();
        relaxed.relax();
        assert!(
            relaxed.push(&close) && relaxed.is_complete(),
            "{:?} + {:?} is not complete to the validator",
            String::from_utf8_lossy(prefix),
            String::from_utf8_lossy(&close)
        );
        let mut text = prefix.to_vec();
        text.extend_from_slice(&close);
        // A cut inside a multi-byte character leaves it incomplete; the
        // reply reaches the client as decoded text, where it is U+FFFD,
        // so parse what the client parses.
        let wire = String::from_utf8_lossy(&text);
        let parsed: serde_json::Value =
            serde_json::from_str(&wire).unwrap_or_else(|e| panic!("{wire:?} does not parse: {e}"));
        assert!(parsed.is_object());
        text
    }

    fn closed(prefix: &str) -> String {
        String::from_utf8(force_close(prefix.as_bytes())).unwrap()
    }

    /// Tests spell a `\u` escape as `%`, so the source never holds one
    /// (some editors and tools decode them).
    fn u(text: &str) -> String {
        text.replace('%', "\\u")
    }

    #[test]
    fn every_open_state_closes_into_valid_json() {
        let cases: &[(&str, &str)] = &[
            ("", "{}"),
            ("  ", "  {}"),
            ("{", "{}"),
            // Inside a string value, mid-escape, mid-\u.
            (r#"{"a": "text"#, r#"{"a": "text"}"#),
            (r#"{"a": "x\"#, r#"{"a": "x\\"}"#),
            (r#"{"a": "%"#, r#"{"a": "%0020"}"#),
            (r#"{"a": "%0"#, r#"{"a": "%0020"}"#),
            (r#"{"a": "%00e"#, r#"{"a": "%00e0"}"#),
            (r#"{"a": "%000"#, r#"{"a": "%0009"}"#),
            // A key: mid-key, after it before the colon, after the colon.
            (r#"{"ke"#, r#"{"ke":null}"#),
            (r#"{"key""#, r#"{"key":null}"#),
            (r#"{"key" "#, r#"{"key" :null}"#),
            (r#"{"key":"#, r#"{"key":null}"#),
            (r#"{"key": "#, r#"{"key": null}"#),
            // After a trailing comma: a key must come.
            (r#"{"a": 1,"#, r#"{"a": 1,"":null}"#),
            (r#"{"a": [1,"#, r#"{"a": [1,null]}"#),
            (r#"{"a": ["#, r#"{"a": []}"#),
            // Numbers in every state.
            (r#"{"n": -"#, r#"{"n": -0}"#),
            (r#"{"n": 0"#, r#"{"n": 0}"#),
            (r#"{"n": 12"#, r#"{"n": 12}"#),
            (r#"{"n": 1."#, r#"{"n": 1.0}"#),
            (r#"{"n": 1.5"#, r#"{"n": 1.5}"#),
            (r#"{"n": 1e"#, r#"{"n": 1e0}"#),
            (r#"{"n": 1E+"#, r#"{"n": 1E+0}"#),
            (r#"{"n": 1e-7"#, r#"{"n": 1e-7}"#),
            (r#"{"n": [1, 2"#, r#"{"n": [1, 2]}"#),
            // Literals.
            (r#"{"t": t"#, r#"{"t": true}"#),
            (r#"{"t": tr"#, r#"{"t": true}"#),
            (r#"{"f": fals"#, r#"{"f": false}"#),
            (r#"{"z": nu"#, r#"{"z": null}"#),
            // After a complete value.
            (r#"{"a": {"b": 1}"#, r#"{"a": {"b": 1}}"#),
            (r#"{"a": "b" "#, r#"{"a": "b" }"#),
        ];
        for (prefix, want) in cases {
            let (prefix, want) = (u(prefix), u(want));
            assert_eq!(closed(&prefix), want, "from {prefix:?}");
        }
    }

    #[test]
    fn depth_five_closes_innermost_first() {
        assert_eq!(
            closed(r#"{"a": [{"b": [{"c": "deep"#),
            r#"{"a": [{"b": [{"c": "deep"}]}]}"#
        );
        assert_eq!(closed(r#"{"a": [[[[{"k"#), r#"{"a": [[[[{"k":null}]]]]}"#);
        assert_eq!(closed(r#"{"a": [[[[1"#), r#"{"a": [[[[1]]]]}"#);
    }

    /// The close never repeats a key: a key it would complete as a
    /// repeat is suffixed, the anti-repeat rule that would otherwise
    /// refuse its closing quote.
    #[test]
    fn a_close_never_completes_a_repeated_key() {
        assert_eq!(closed(r#"{"a": 1, "a"#), r#"{"a": 1, "a_":null}"#);
        assert_eq!(closed(r#"{"": 1, "_": 2,"#), r#"{"": 1, "_": 2,"__":null}"#);
        let text = closed(r#"{"a": 1, "a\"#);
        assert_eq!(text, r#"{"a": 1, "a\\":null}"#);
    }

    /// Repeated array elements are valid JSON; the close may complete
    /// one (the relaxed validator allows it).
    #[test]
    fn a_close_may_complete_a_repeated_element() {
        assert_eq!(closed(r#"{"t": [1, 1"#), r#"{"t": [1, 1]}"#);
        assert_eq!(closed(r#"{"t": ["ai", "ai"#), r#"{"t": ["ai", "ai"]}"#);
        assert_eq!(closed(r#"{"t": [true, tr"#), r#"{"t": [true, true]}"#);
    }

    /// A string at the length cap still closes, including one caught
    /// mid-escape at the cap.
    #[test]
    fn a_string_at_its_cap_closes() {
        let long = "x".repeat(MAX_STRING_BYTES - 1);
        closed(&format!("{{\"s\": \"{long}\\"));
        closed(&format!("{{\"s\": \"{long}\\u00"));
        let full = "x".repeat(MAX_STRING_BYTES);
        closed(&format!("{{\"s\": \"{full}"));
    }

    /// Lone surrogates are refused (strict parsers reject them), pairs
    /// are accepted, and a close in any surrogate state yields a pair.
    #[test]
    fn surrogates_must_pair() {
        let whole = |t: &str| accepts_whole(&u(t));
        assert_eq!(whole(r#"{"e": "%d83d%de00"}"#), (true, true), "a pair");
        assert_eq!(whole(r#"{"e": "%D7FF%E000%dbff%dfff"}"#), (true, true));
        assert!(!whole(r#"{"e": "%d83d"}"#).0, "lone high");
        assert!(!whole(r#"{"e": "%d83dx"#).0, "high then text");
        assert!(!whole(r#"{"e": "%de00"#).0, "lone low");
        assert!(!whole(r#"{"e": "%d83d%0041"#).0, "high then non-low");
        for prefix in [
            r#"{"e": "%d8"#,
            r#"{"e": "%d83"#,
            r#"{"e": "%d83d"#,
            r#"{"e": "%d83d\"#,
            r#"{"e": "%d83d%"#,
            r#"{"e": "%d83d%d"#,
            r#"{"e": "%d83d%de"#,
            r#"{"e": "%d83d%de0"#,
            r#"{"e": "%D"#,
            r#"{"k%d83d%de0"#,
        ] {
            closed(&u(prefix));
        }
        assert_eq!(closed(&u(r#"{"e": "%d8"#)), u(r#"{"e": "%d800%dc00"}"#));
        assert_eq!(closed(&u(r#"{"e": "%d83d%"#)), u(r#"{"e": "%d83d%dc00"}"#));
    }

    /// Every cut of a varied document closes into valid JSON that starts
    /// with the cut: the close is a pure extension from any byte.
    #[test]
    fn every_prefix_of_real_documents_closes() {
        let docs = [
            r#"{"entities": [{"name": "India", "type": "country"}, {"name": "GCC", "type": "organization"}], "events": [{"type": "partnership", "actor": "India and GCC", "object": "FTA negotiations", "summary": ""}], "themes": ["trade", "diplomacy"]}"#,
            "{\n  \"a\": [1, -2.5e+3, 0, 0.25, true, false, null],\n  \"b\": {\"c\": {\"d\": [[], [{}], \"q\\\"uo\\\\te\\n\\u00e9\\ud83d\\ude00\"]}},\n  \"é\": \"日本語\"\n}",
            r#"{"x":{"y":{"z":{"w":{"v":[[[["deep"]]]]}}}},"k":[{"a":1},{"a":2}]}"#,
        ];
        for doc in docs {
            let bytes = doc.as_bytes();
            assert_eq!(accepts_whole(doc), (true, true), "{doc}");
            for cut in 0..=bytes.len() {
                let text = force_close(&bytes[..cut]);
                assert!(text.starts_with(&bytes[..cut]));
            }
        }
    }
}
