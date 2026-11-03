//! Tool calls whose arguments always fit the tool's schema.
//!
//! A reply that may call tools is free text until the model opens a call
//! with its family's marker (Qwen 3's `<tool_call>`), or, for a family
//! whose call *is* the reply (Llama 3.1), until its first non-whitespace
//! byte is the call's `{`. From there the reply is held to the call's
//! *frame* ([`Step`]s: literal bytes, optional whitespace, the tool's
//! name, its arguments) until the frame is complete: the name must be
//! one of the offered tools (the named one under `tool_choice`), the
//! arguments a value that tool's compiled parameters schema admits (the
//! structured-outputs automaton of [`crate::schema`]), and the family's
//! close marker follows. Then the reply is free again (more calls, text,
//! or its end), or, for a single-call family, must end.
//!
//! The arguments are JSON in most families; Gemma 4 ([`Step::GemmaArgs`])
//! and Qwen3-Coder ([`Step::XmlArgs`], `<parameter=KEY>` tags with string
//! values as raw text) write their own syntax, which is translated to
//! the JSON it stands for on the way into the same schema automaton.
//!
//! `tool_choice: "required"` or a named tool forces the call from the
//! first byte the constraint shapes: the open marker and the frame.
//! Under `auto`, a call the model begins that turns out not to name an
//! offered tool (a function it made up, or a JSON object that is no
//! call) is let go before its name completes, and the reply goes on as
//! free text: the reference reports such a reply as text, and forcing an
//! offered name onto it would invent a call the model did not mean.
//!
//! Like [`crate::OutputConstraint`] the constraint can wait behind a
//! gate (a reasoning model's `</think>`), and it keeps a call it has
//! begun closable within the token budget: once the budget only just
//! covers the bytes that finish the frame, only those bytes are accepted
//! (the arguments may then leave the schema, as a forced JSON close
//! may), and a call is not opened when there is no room to finish it.

use std::cell::Cell;
use std::sync::Arc;

use crate::constraint::FORCE_CLOSE_MARGIN;
use crate::schema::{Schema, SchemaValidator};

/// Longest whitespace run one [`Step::Ws`] accepts.
pub const MAX_FRAME_WS: usize = 16;

/// One piece of a call's frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// These bytes, exactly.
    Lit(Vec<u8>),
    /// Up to [`MAX_FRAME_WS`] bytes of JSON whitespace.
    Ws,
    /// The tool's name: a JSON string (`quoted`), or bare, ended by the
    /// first byte that cannot extend it.
    Name { quoted: bool },
    /// The arguments: a value the chosen tool's schema admits.
    Args,
    /// The arguments in Gemma 4's syntax (bare keys, strings between
    /// `<|"|>` delimiters), checked as the JSON they stand for.
    GemmaArgs,
    /// The arguments in Qwen3-Coder's XML syntax, up to and including the
    /// `</function>` that ends them: any number of
    /// `<parameter=KEY>\nVALUE\n</parameter>` (whitespace between them),
    /// checked as the JSON object they stand for. A value whose property
    /// is a string ([`xml_string_keys`]) is the string's raw text; any
    /// other value is JSON.
    XmlArgs,
}

/// The keys of a tool's `parameters` whose values Qwen3-Coder writes as
/// bare text: properties whose `type` is `"string"` (alone or beside
/// `"null"`), or, without a `type`, whose `enum` / `const` holds only
/// strings. Every other value (numbers, booleans, objects, arrays,
/// untyped and undeclared keys) is written, and read, as JSON. The call
/// parser and the constraint both decide by this list, so a value the
/// constraint let through always reads back as the JSON it checked.
pub fn xml_string_keys(parameters: &serde_json::Value) -> Vec<String> {
    use serde_json::Value;
    let Some(props) = parameters.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let is_str = |v: &Value| v.as_str() == Some("string");
    props
        .iter()
        .filter(|(_, p)| match p.get("type") {
            Some(t @ Value::String(_)) => is_str(t),
            Some(Value::Array(ts)) => {
                ts.iter().any(is_str) && ts.iter().all(|t| is_str(t) || t.as_str() == Some("null"))
            }
            Some(_) => false,
            None => match (p.get("enum"), p.get("const")) {
                (Some(Value::Array(vs)), _) => !vs.is_empty() && vs.iter().all(Value::is_string),
                (None, Some(c)) => c.is_string(),
                _ => false,
            },
        })
        .map(|(k, _)| k.clone())
        .collect()
}

/// How a family writes its calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFormat {
    /// The marker that opens a call inside free text. Empty: the call is
    /// the whole reply (its frame begins at the reply's first byte).
    pub open: Vec<u8>,
    /// For a bare call (`open` empty): a marker the reply may begin with
    /// before the call (Llama's `<|python_tag|>`). Empty for none.
    pub lead: Vec<u8>,
    /// The frame after the open marker.
    pub steps: Vec<Step>,
    /// One call ends the reply.
    pub single: bool,
    /// A second way into a call from free text: these bytes are the
    /// literal at `steps[.1]`, and seeing them opens the frame just past
    /// it, as if `open` and the steps before it had been written.
    /// Qwen3-Coder sometimes starts a call at `<function=` without its
    /// `<tool_call>`. `None` for none.
    pub alt_open: Option<(Vec<u8>, usize)>,
}

/// One offered tool: its name as the model writes it and its compiled
/// parameters schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSpec {
    pub name: String,
    pub schema: Arc<Schema>,
}

/// `tool_choice`, resolved against the offered tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// The model calls a tool or not, as it likes.
    Auto,
    /// The reply begins with a call to some tool.
    Required,
    /// The reply begins with a call to this tool (an index into the
    /// tools).
    Named(usize),
}

#[derive(Debug, Clone)]
enum Phase {
    /// Bare form, before anything but whitespace and the lead marker.
    /// `ws`: whitespace bytes seen; `lead`: bytes of the lead marker seen
    /// (`usize::MAX` once it is complete).
    Start { ws: usize, lead: usize },
    /// Free text, watching for the open marker.
    Free,
    /// Free text that can no longer become a call.
    Text,
    /// Inside a call's frame.
    Call(Box<Frame>),
    /// A single-call reply's call is complete: only the end may follow.
    Done,
}

#[derive(Debug, Clone)]
struct Frame {
    /// The steps the frame walks: the format's own, or, for a forced
    /// call, whitespace and the open marker before them.
    forced: bool,
    step: usize,
    /// Bytes into a literal, or whitespace bytes seen.
    off: usize,
    /// The name's bytes so far, as spelled.
    name: Vec<u8>,
    tool: Option<usize>,
    args: Option<ArgsDoc>,
    /// The arguments left their schema (a forced close, or a byte the
    /// sampler's last resort committed).
    unsat: bool,
}

/// What a byte did to a frame.
enum Fed {
    Taken,
    Refused,
    /// The frame completed before this byte: it belongs to what follows.
    Over,
}

#[derive(Debug)]
struct Shared {
    format: CallFormat,
    /// `format.steps`, and the forced call's steps (whitespace and the
    /// open marker first).
    forced_steps: Vec<Step>,
    tools: Vec<ToolSpec>,
    /// Per tool, its name as the frame spells it (quoted or bare).
    spelled: Vec<(Vec<u8>, Vec<u8>)>,
    /// Per tool, the keys whose values [`Step::XmlArgs`] reads as bare
    /// text ([`xml_string_keys`]).
    xml_strings: Vec<Arc<Vec<String>>>,
    choice: Choice,
}

/// The constraint; see the module documentation.
#[derive(Debug, Clone)]
pub struct ToolCallConstraint {
    shared: Arc<Shared>,
    gate: Option<Vec<u8>>,
    /// Recent bytes: the gate's marker or the open marker in progress.
    tail: Vec<u8>,
    phase: Phase,
    remaining: Option<usize>,
    forced: Option<Vec<u8>>,
    forced_bytes: usize,
    /// Forced mode began: validators built from here on are relaxed too.
    relaxed: bool,
    shaped: Cell<bool>,
    calls: u32,
    /// Every finished call's arguments stayed inside its schema.
    satisfied: bool,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn json_quoted(name: &str) -> Vec<u8> {
    serde_json::to_vec(name).unwrap_or_default()
}

impl ToolCallConstraint {
    /// A reply that may call `tools` in `format`, shaped from its first
    /// byte, or once `after` has appeared when it is given.
    pub fn new(
        format: CallFormat,
        tools: Vec<ToolSpec>,
        choice: Choice,
        after: Option<&[u8]>,
    ) -> Self {
        let mut forced_steps = vec![Step::Ws];
        if !format.open.is_empty() {
            forced_steps.push(Step::Lit(format.open.clone()));
        }
        forced_steps.extend(format.steps.iter().cloned());
        let spelled = tools
            .iter()
            .map(|t| (json_quoted(&t.name), t.name.as_bytes().to_vec()))
            .collect();
        let xml = format.steps.contains(&Step::XmlArgs);
        let xml_strings = tools
            .iter()
            .map(|t| {
                let keys = if xml {
                    serde_json::from_str(t.schema.source())
                        .map(|v| xml_string_keys(&v))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                Arc::new(keys)
            })
            .collect();
        let shared = Arc::new(Shared {
            format,
            forced_steps,
            tools,
            spelled,
            xml_strings,
            choice,
        });
        let mut c = Self {
            phase: Phase::Free,
            shared,
            gate: after.map(<[u8]>::to_vec),
            tail: Vec::new(),
            remaining: None,
            forced: None,
            forced_bytes: 0,
            relaxed: false,
            shaped: Cell::new(false),
            calls: 0,
            satisfied: true,
        };
        if c.gate.is_none() {
            c.phase = c.first_phase();
        }
        c
    }

    /// The phase the shaped part of the reply begins in.
    fn first_phase(&self) -> Phase {
        let s = &self.shared;
        match s.choice {
            Choice::Auto if s.format.open.is_empty() => Phase::Start { ws: 0, lead: 0 },
            Choice::Auto => Phase::Free,
            Choice::Required | Choice::Named(_) => Phase::Call(Box::new(self.frame(true))),
        }
    }

    fn frame(&self, forced: bool) -> Frame {
        let mut f = Frame {
            forced,
            step: 0,
            off: 0,
            name: Vec::new(),
            tool: None,
            args: None,
            unsat: false,
        };
        self.enter(&mut f);
        f
    }

    fn steps(&self, forced: bool) -> &[Step] {
        if forced {
            &self.shared.forced_steps
        } else {
            &self.shared.format.steps
        }
    }

    /// Set up the step `f` has just reached.
    fn enter(&self, f: &mut Frame) {
        f.off = 0;
        let (gemma, xml) = match self.steps(f.forced).get(f.step) {
            Some(Step::Args) => (false, false),
            Some(Step::GemmaArgs) => (true, false),
            Some(Step::XmlArgs) => (false, true),
            _ => return,
        };
        let tool = f.tool.unwrap_or(0);
        let mut v = ArgsDoc {
            v: SchemaValidator::schema(self.shared.tools[tool].schema.clone()),
            g4: gemma.then(G4::default),
            xml: xml.then(|| Xml::new(self.shared.xml_strings[tool].clone())),
        };
        if self.relaxed {
            v.relax();
        }
        if xml {
            // The object the parameters stand for opens with the step.
            v.v.push(b"{");
        }
        f.args = Some(v);
    }

    /// Names the frame may still write: all, or the named one.
    fn candidates(&self) -> impl Iterator<Item = usize> + '_ {
        let n = self.shared.tools.len();
        let only = match self.shared.choice {
            Choice::Named(i) => Some(i),
            _ => None,
        };
        (0..n).filter(move |&i| only.is_none_or(|o| o == i))
    }

    fn spelled(&self, tool: usize, quoted: bool) -> &[u8] {
        let (q, bare) = &self.shared.spelled[tool];
        if quoted { q } else { bare }
    }

    /// Feed one byte to the frame.
    fn feed_frame(&self, f: &mut Frame, b: u8, committing: bool) -> Fed {
        loop {
            let steps = self.steps(f.forced);
            let Some(step) = steps.get(f.step) else {
                return Fed::Over;
            };
            match step {
                Step::Lit(l) => {
                    if l.get(f.off) == Some(&b) {
                        f.off += 1;
                        if f.off == l.len() {
                            f.step += 1;
                            self.enter(f);
                        }
                        return Fed::Taken;
                    }
                    return Fed::Refused;
                }
                Step::Ws => {
                    if is_ws(b) && f.off < MAX_FRAME_WS {
                        f.off += 1;
                        return Fed::Taken;
                    }
                    f.step += 1;
                    self.enter(f);
                }
                Step::Name { quoted } => {
                    let quoted = *quoted;
                    f.name.push(b);
                    if self
                        .candidates()
                        .any(|i| self.spelled(i, quoted).starts_with(&f.name))
                    {
                        if quoted {
                            if let Some(i) = self
                                .candidates()
                                .find(|&i| self.spelled(i, quoted) == f.name.as_slice())
                            {
                                f.tool = Some(i);
                                f.step += 1;
                                self.enter(f);
                            }
                        }
                        return Fed::Taken;
                    }
                    f.name.pop();
                    // A bare name ends at the first byte that cannot
                    // extend it.
                    let done = (!quoted)
                        .then(|| {
                            self.candidates()
                                .find(|&i| self.spelled(i, quoted) == f.name.as_slice())
                        })
                        .flatten();
                    match done {
                        Some(i) => {
                            f.tool = Some(i);
                            f.step += 1;
                            self.enter(f);
                        }
                        None => return Fed::Refused,
                    }
                }
                Step::Args | Step::GemmaArgs | Step::XmlArgs => {
                    let v = f.args.as_mut().expect("validator set on entering Args");
                    if v.is_complete() {
                        f.step += 1;
                        self.enter(f);
                        continue;
                    }
                    let ok = v.feed(b, committing);
                    if !ok {
                        return Fed::Refused;
                    }
                    // A complete value takes nothing more: settle the step
                    // now, so a frame that ends here is seen as ended.
                    if v.is_complete() {
                        if !v.satisfied() {
                            f.unsat = true;
                        }
                        f.step += 1;
                        self.enter(f);
                    }
                    return Fed::Taken;
                }
            }
        }
    }

    /// The frame's walk is over: count it and move on.
    fn finish_call(&mut self) {
        self.calls += 1;
        self.tail.clear();
        self.phase = if self.shared.format.single {
            Phase::Done
        } else {
            Phase::Free
        };
    }

    /// Feed one byte; `false` when it is refused.
    fn feed(&mut self, b: u8, committing: bool) -> bool {
        if let Some(marker) = &self.gate {
            self.tail.push(b);
            if self.tail.ends_with(marker) {
                self.gate = None;
                self.tail.clear();
                self.phase = self.first_phase();
            } else if self.tail.len() >= marker.len() {
                self.tail.remove(0);
            }
            return true;
        }
        loop {
            match &mut self.phase {
                Phase::Text => return true,
                Phase::Done => return false,
                Phase::Free => {
                    let open = &self.shared.format.open;
                    self.tail.push(b);
                    if self.tail.ends_with(open) {
                        self.tail.clear();
                        self.phase = Phase::Call(Box::new(self.frame(false)));
                    } else if let Some(step) = self.alt_opened() {
                        self.tail.clear();
                        let mut f = self.frame(false);
                        f.step = step;
                        self.enter(&mut f);
                        self.phase = Phase::Call(Box::new(f));
                    } else if self.tail.len() >= self.longest_open() {
                        self.tail.remove(0);
                    }
                    return true;
                }
                Phase::Start { ws, lead } => {
                    let lead_marker = &self.shared.format.lead;
                    if *lead != usize::MAX && *lead > 0 {
                        if lead_marker.get(*lead) == Some(&b) {
                            *lead += 1;
                            if *lead == lead_marker.len() {
                                *lead = usize::MAX;
                            }
                            return true;
                        }
                        self.phase = Phase::Text;
                        return true;
                    }
                    if is_ws(b) && *ws < MAX_FRAME_WS {
                        *ws += 1;
                        return true;
                    }
                    if *lead == 0 && !lead_marker.is_empty() && lead_marker[0] == b {
                        *lead = 1;
                        if lead_marker.len() == 1 {
                            *lead = usize::MAX;
                        }
                        return true;
                    }
                    if self.first_frame_byte() == Some(b) {
                        self.phase = Phase::Call(Box::new(self.frame(false)));
                        continue;
                    }
                    self.phase = Phase::Text;
                    return true;
                }
                Phase::Call(_) => {
                    let Phase::Call(mut f) = std::mem::replace(&mut self.phase, Phase::Text) else {
                        unreachable!()
                    };
                    let fed = self.feed_frame(&mut f, b, committing);
                    let over = f.step >= self.steps(f.forced).len();
                    match fed {
                        Fed::Taken => {
                            if over {
                                if f.unsat {
                                    self.satisfied = false;
                                }
                                self.finish_call();
                            } else {
                                self.phase = Phase::Call(f);
                            }
                            return true;
                        }
                        Fed::Over => {
                            self.finish_call();
                            continue;
                        }
                        Fed::Refused => {
                            // Under `auto`, a call the model began that
                            // does not name an offered tool (`{"name":
                            // "math", ...`, or an object that is no call)
                            // is not one of ours: it is let go as text,
                            // as the reference reports it, rather than
                            // bent into a call to a tool the model did
                            // not mean. Once a name is read, its schema
                            // holds.
                            if self.shared.choice == Choice::Auto && f.tool.is_none() {
                                self.tail.clear();
                                self.phase = if self.shared.format.open.is_empty() {
                                    Phase::Text
                                } else {
                                    Phase::Free
                                };
                                return true;
                            }
                            if committing {
                                // The bytes go out anyway (the sampler's
                                // last resort): the call is abandoned.
                                self.satisfied = false;
                                self.phase = Phase::Text;
                                return true;
                            }
                            self.phase = Phase::Call(f);
                            return false;
                        }
                    }
                }
            }
        }
    }

    /// The step the frame resumes at when the free text just ended with
    /// the alternate open marker.
    fn alt_opened(&self) -> Option<usize> {
        let (marker, at) = self.shared.format.alt_open.as_ref()?;
        self.tail.ends_with(marker).then_some(at + 1)
    }

    /// The longest marker free text is watched for.
    fn longest_open(&self) -> usize {
        let f = &self.shared.format;
        f.open
            .len()
            .max(f.alt_open.as_ref().map_or(0, |(m, _)| m.len()))
    }

    /// The first byte of a bare call's frame (its first literal's).
    fn first_frame_byte(&self) -> Option<u8> {
        self.shared.format.steps.iter().find_map(|s| match s {
            Step::Lit(l) => l.first().copied(),
            Step::Ws => None,
            _ => None,
        })
    }

    fn apply(&mut self, bytes: &[u8], committing: bool) -> bool {
        bytes.iter().all(|&b| self.feed(b, committing))
    }

    /// The bytes that finish the call in progress (none outside a call:
    /// free text can end anywhere).
    pub fn closing(&self) -> Vec<u8> {
        let Phase::Call(f) = &self.phase else {
            return Vec::new();
        };
        let steps = self.steps(f.forced);
        let mut out = Vec::new();
        let shortest = |quoted: bool, prefix: &[u8]| -> Vec<u8> {
            self.candidates()
                .map(|i| self.spelled(i, quoted))
                .filter(|s| s.starts_with(prefix))
                .min_by_key(|s| s.len())
                .map(|s| s[prefix.len()..].to_vec())
                .unwrap_or_default()
        };
        for (i, step) in steps.iter().enumerate().skip(f.step) {
            let here = i == f.step;
            match step {
                Step::Lit(l) => out.extend_from_slice(if here { &l[f.off..] } else { l }),
                Step::Ws => {}
                Step::Name { quoted } => {
                    out.extend(shortest(*quoted, if here { &f.name } else { &[] }))
                }
                Step::Args | Step::GemmaArgs => match (&f.args, here) {
                    (Some(v), true) => out.extend(v.closing()),
                    _ => out.extend_from_slice(b"{}"),
                },
                Step::XmlArgs => match (&f.args, here) {
                    (Some(v), true) => out.extend(v.closing()),
                    _ => out.extend_from_slice(XML_FUNC_END),
                },
            }
        }
        out
    }

    /// Whether a token decoding to `bytes` may come next.
    pub fn accepts(&self, bytes: &[u8]) -> bool {
        if let Some(close) = &self.forced {
            return !bytes.is_empty() && close.starts_with(bytes);
        }
        // Free text that does not reach a marker: always fine.
        match (&self.gate, &self.phase) {
            (None, Phase::Text) => return true,
            (None, Phase::Free) | (Some(_), _) => {
                let marker = self.gate.as_deref().unwrap_or(&self.shared.format.open);
                let mut probe = self.tail.clone();
                probe.extend_from_slice(bytes);
                let reaches = |m: &[u8]| probe.windows(m.len().max(1)).any(|w| w == m);
                let alt = match (&self.gate, &self.shared.format.alt_open) {
                    (None, Some((m, _))) => reaches(m),
                    _ => false,
                };
                if !reaches(marker) && !alt {
                    return true;
                }
            }
            (None, Phase::Call(_) | Phase::Done) if bytes.is_empty() => return false,
            _ => {}
        }
        let mut trial = self.clone();
        if !trial.apply(bytes, false) {
            return false;
        }
        let close_after = trial.closing().len();
        let fits = match self.remaining {
            Some(r) => {
                close_after < r
                    && (close_after + FORCE_CLOSE_MARGIN < r - 1
                        || close_after <= self.closing().len())
            }
            None => true,
        };
        if !fits {
            self.shaped.set(true);
        }
        fits
    }

    /// Whether the reply may end here: not inside a call, and not before
    /// a call `tool_choice` requires.
    pub fn accepts_end(&self) -> bool {
        if self.gate.is_some() {
            return true;
        }
        match &self.phase {
            Phase::Call(_) => false,
            Phase::Start { .. } | Phase::Free | Phase::Text | Phase::Done => true,
        }
    }

    /// Whether a control token (a marker the vocabulary spells as one
    /// token, whose bytes are its name) decoding to `bytes` may come next:
    /// anywhere in free text, and inside a call only where the frame
    /// expects a marker (a literal, or Gemma 4's string delimiter), never
    /// as the content of a name or a value. A bare name that is already a
    /// whole offered name may be ended by the marker after it (Mistral's
    /// `[ARGS]`, one control token in its vocabulary).
    pub fn accepts_control(&self, bytes: &[u8]) -> bool {
        let at_marker = match &self.phase {
            Phase::Call(f) => match self.steps(f.forced).get(f.step) {
                Some(Step::Lit(_) | Step::Ws) => true,
                Some(Step::Name { quoted: false }) => self
                    .candidates()
                    .any(|i| self.spelled(i, false) == f.name.as_slice()),
                Some(Step::GemmaArgs) => bytes == G4_DELIM,
                _ => false,
            },
            Phase::Done => false,
            _ => true,
        };
        at_marker && self.accepts(bytes)
    }

    /// Inside a call, or past a single-call reply's call: the frame is
    /// shaping tokens.
    pub fn in_call(&self) -> bool {
        matches!(self.phase, Phase::Call(_) | Phase::Done)
    }

    /// Record a token the loop emitted. Returns [`Self::is_complete`].
    pub fn commit(&mut self, bytes: &[u8]) -> bool {
        self.apply(bytes, true);
        if self.forced.is_some() {
            self.forced_bytes += bytes.len();
            self.forced = Some(self.closing());
        }
        self.is_complete()
    }

    /// A single-call reply's call is complete: the reply ends here.
    pub fn is_complete(&self) -> bool {
        matches!(self.phase, Phase::Done)
    }

    /// See [`crate::OutputConstraint::set_budget`]; only a call in
    /// progress is closed.
    pub fn set_budget(&mut self, remaining: usize) {
        self.remaining = Some(remaining);
        if self.forced.is_some() || !matches!(self.phase, Phase::Call(_)) {
            return;
        }
        let close = self.closing();
        if remaining <= close.len() + FORCE_CLOSE_MARGIN {
            self.relaxed = true;
            if let Phase::Call(f) = &mut self.phase {
                if let Some(v) = f.args.as_mut() {
                    v.relax();
                }
            }
            self.forced = Some(close);
        }
    }

    pub fn clear_budget(&mut self) {
        self.remaining = None;
    }

    pub fn force_closed(&self) -> Option<usize> {
        self.forced.as_ref().map(|_| self.forced_bytes)
    }

    pub fn budget_shaped(&self) -> bool {
        self.forced.is_some() || self.shaped.get()
    }

    /// Calls completed so far.
    pub fn calls(&self) -> u32 {
        self.calls
    }

    /// Every completed call's arguments stayed inside their schema (false
    /// after a forced close or an abandoned call).
    pub fn calls_satisfied(&self) -> bool {
        self.satisfied
    }
}

/// Gemma 4's string delimiter.
const G4_DELIM: &[u8] = b"<|\"|>";

/// A call's arguments as the validator follows them; Gemma 4's are
/// translated to the JSON they stand for on the way in.
#[derive(Debug, Clone)]
struct ArgsDoc {
    v: SchemaValidator,
    g4: Option<G4>,
    xml: Option<Xml>,
}

const XML_PARAM: &[u8] = b"<parameter=";
const XML_PARAM_END: &[u8] = b"</parameter>";
/// The value's end as the template writes it: the newline before the
/// tag is not part of the value.
const XML_PARAM_END_NL: &[u8] = b"\n</parameter>";
const XML_FUNC_END: &[u8] = b"</function>";

/// Where Qwen3-Coder's argument syntax is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XmlState {
    /// Between parameters (or before the first): whitespace, then
    /// `<parameter=` or `</function>`. `ws` counts the whitespace.
    Between { ws: usize },
    /// The key, up to `>`.
    Key,
    /// Just past `>`: one newline here separates, it is not the value.
    ValueStart,
    /// A string property's raw text.
    Str,
    /// Any other value, as JSON: nesting depth and string state outside
    /// the validator, so the end tag is only looked for at the top, and
    /// `any`: a non-whitespace byte has been written.
    Raw {
        depth: u32,
        in_str: bool,
        esc: bool,
        any: bool,
    },
    /// `</function>` read: the object is closed.
    Done,
}

/// Qwen3-Coder's argument syntax as JSON, a byte at a time:
/// `<parameter=KEY>` opens a member (`"KEY":`), a string property's text
/// becomes a JSON string (escaped as JSON needs), any other value passes
/// through as JSON, `\n</parameter>` (or `</parameter>`) ends the value,
/// `</function>` closes the object. Bytes that may begin a tag are held
/// until they are told apart from content.
#[derive(Debug, Clone)]
struct Xml {
    strings: Arc<Vec<String>>,
    state: XmlState,
    pend: Vec<u8>,
    key: Vec<u8>,
    first: bool,
}

impl Xml {
    fn new(strings: Arc<Vec<String>>) -> Self {
        Self {
            strings,
            state: XmlState::Between { ws: 0 },
            pend: Vec::new(),
            key: Vec::new(),
            first: true,
        }
    }

    /// What the validator is fed when `<parameter=` completes.
    fn separator(&self) -> &'static [u8] {
        if self.first { b"\"" } else { b",\"" }
    }

    fn key_is_string(&self, key: &[u8]) -> bool {
        self.strings.iter().any(|k| k.as_bytes() == key)
    }
}

/// A JSON value's byte, tracked outside the validator: nesting depth,
/// string state, and whether anything but whitespace has been written.
fn raw_step(state: XmlState, b: u8) -> XmlState {
    let XmlState::Raw {
        mut depth,
        mut in_str,
        mut esc,
        mut any,
    } = state
    else {
        return state;
    };
    if in_str {
        match (esc, b) {
            (true, _) => esc = false,
            (false, b'\\') => esc = true,
            (false, b'"') => in_str = false,
            _ => {}
        }
    } else {
        match b {
            b'"' => in_str = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    if !is_ws(b) {
        any = true;
    }
    XmlState::Raw {
        depth,
        in_str,
        esc,
        any,
    }
}

/// `bytes` as the inside of a JSON string.
fn json_escaped(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            b if b < 0x20 => out.extend_from_slice(format!("\\u{b:04x}").as_bytes()),
            b => out.push(b),
        }
    }
    out
}

/// Gemma 4's argument syntax as JSON, a byte at a time: `<|"|>` opens and
/// closes a string (whose bytes are escaped as JSON needs), a bare key
/// after `{` or `,` gets its quotes, everything else is JSON already.
#[derive(Debug, Clone, Default)]
struct G4 {
    /// Bytes that may be the start of the delimiter.
    pend: Vec<u8>,
    /// Inside a delimited string.
    in_str: bool,
    /// Inside a JSON string written with `"` (passed through).
    in_json_str: bool,
    esc: bool,
    /// After `{` or `,` in an object: a bare key may begin.
    key_pos: bool,
    in_key: bool,
    /// Open containers, `{` or `[`.
    stack: Vec<u8>,
}

fn is_key_byte(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric() || b >= 0x80
}

impl ArgsDoc {
    fn push(&mut self, bytes: &[u8], committing: bool) -> bool {
        if committing {
            self.v.commit(bytes)
        } else {
            self.v.push(bytes)
        }
    }

    fn feed(&mut self, b: u8, committing: bool) -> bool {
        if let Some(mut x) = self.xml.take() {
            let ok = self.feed_xml(&mut x, b, committing);
            self.xml = Some(x);
            return ok;
        }
        let Some(mut g) = self.g4.take() else {
            return self.push(&[b], committing);
        };
        let ok = self.feed_g4(&mut g, b, committing);
        self.g4 = Some(g);
        ok
    }

    /// Whether the JSON value just written (at the top of a parameter) is
    /// complete: the object may go on or close after it. Some byte that
    /// continues an unfinished value would be accepted instead, so one
    /// of `,` and `}` is accepted exactly when the value is done (a
    /// missing required key refuses `}`, but then `,` stands).
    fn raw_value_done(&self) -> bool {
        let mut a = self.v.clone();
        let mut b = self.v.clone();
        a.push(b",") || b.push(b"}")
    }

    fn feed_xml(&mut self, x: &mut Xml, b: u8, committing: bool) -> bool {
        match x.state {
            XmlState::Done => false,
            XmlState::Between { ws } => {
                if x.pend.is_empty() {
                    if is_ws(b) {
                        if ws >= MAX_FRAME_WS {
                            return false;
                        }
                        x.state = XmlState::Between { ws: ws + 1 };
                        return true;
                    }
                    if b != b'<' {
                        return false;
                    }
                }
                x.pend.push(b);
                if x.pend == XML_PARAM {
                    x.pend.clear();
                    let sep = x.separator();
                    x.first = false;
                    x.key.clear();
                    x.state = XmlState::Key;
                    return self.push(sep, committing);
                }
                if x.pend == XML_FUNC_END {
                    x.pend.clear();
                    x.state = XmlState::Done;
                    return self.push(b"}", committing);
                }
                // A partial tag: what it completes to must be able to
                // stand here.
                let param = XML_PARAM.starts_with(&x.pend) && self.v.clone().push(x.separator());
                let end = XML_FUNC_END.starts_with(&x.pend) && self.v.clone().push(b"}");
                param || end
            }
            XmlState::Key => match b {
                b'>' => {
                    x.state = XmlState::ValueStart;
                    self.push(b"\":", committing)
                }
                // A key is one line and no tag.
                b'\n' | b'\r' | b'<' => false,
                b => {
                    x.key.push(b);
                    self.push(&json_escaped(&[b]), committing)
                }
            },
            XmlState::ValueStart => {
                if x.key_is_string(&x.key) {
                    if !self.push(b"\"", committing) {
                        return false;
                    }
                    x.state = XmlState::Str;
                } else {
                    x.state = XmlState::Raw {
                        depth: 0,
                        in_str: false,
                        esc: false,
                        any: false,
                    };
                }
                if b == b'\n' {
                    return true;
                }
                self.feed_xml(x, b, committing)
            }
            XmlState::Str => {
                if x.pend.is_empty() && b != b'\n' && b != b'<' {
                    return self.push(&json_escaped(&[b]), committing);
                }
                x.pend.push(b);
                if x.pend == XML_PARAM_END_NL || x.pend == XML_PARAM_END {
                    x.pend.clear();
                    x.state = XmlState::Between { ws: 0 };
                    return self.push(b"\"", committing);
                }
                if XML_PARAM_END_NL.starts_with(&x.pend) || XML_PARAM_END.starts_with(&x.pend) {
                    // Held: the string may end here, or the bytes be its
                    // content.
                    return self.v.clone().push(b"\"")
                        || self.v.clone().push(&json_escaped(&x.pend));
                }
                // Told apart: the first held byte is content; the rest
                // may begin the tag again.
                let held = std::mem::take(&mut x.pend);
                if !self.push(&json_escaped(&held[..1]), committing) {
                    return false;
                }
                held[1..].iter().all(|&h| self.feed_xml(x, h, committing))
            }
            XmlState::Raw {
                depth, in_str, any, ..
            } => {
                let top = depth == 0 && !in_str;
                if x.pend.is_empty() && !(top && (b == b'\n' || b == b'<')) {
                    x.state = raw_step(x.state, b);
                    return self.push(&[b], committing);
                }
                x.pend.push(b);
                if x.pend == XML_PARAM_END_NL || x.pend == XML_PARAM_END {
                    if !any || !self.raw_value_done() {
                        return false;
                    }
                    x.pend.clear();
                    x.state = XmlState::Between { ws: 0 };
                    return true;
                }
                if XML_PARAM_END_NL.starts_with(&x.pend) || XML_PARAM_END.starts_with(&x.pend) {
                    return (any && self.raw_value_done()) || self.v.clone().push(&x.pend);
                }
                let held = std::mem::take(&mut x.pend);
                x.state = raw_step(x.state, held[0]);
                if !self.push(&held[..1], committing) {
                    return false;
                }
                held[1..].iter().all(|&h| self.feed_xml(x, h, committing))
            }
        }
    }

    fn feed_g4(&mut self, g: &mut G4, b: u8, committing: bool) -> bool {
        if g.in_json_str {
            match (g.esc, b) {
                (true, _) => g.esc = false,
                (false, b'\\') => g.esc = true,
                (false, b'"') => g.in_json_str = false,
                _ => {}
            }
            return self.push(&[b], committing);
        }
        if !g.pend.is_empty() || b == b'<' {
            g.pend.push(b);
            if g.pend == G4_DELIM {
                g.pend.clear();
                g.in_str = !g.in_str;
                g.key_pos = false;
                return self.push(b"\"", committing);
            }
            if G4_DELIM.starts_with(&g.pend) {
                // Still possibly the delimiter: it must be able to stand
                // here (a literal `<` is only content inside a string).
                let mut quote = self.v.clone();
                return quote.push(b"\"") || (g.in_str && trial_content(&self.v, &g.pend));
            }
            if !g.in_str {
                return false;
            }
            let held = std::mem::take(&mut g.pend);
            return held.iter().all(|&h| self.push_content(h, committing));
        }
        if g.in_str {
            return self.push_content(b, committing);
        }
        if g.in_key {
            if is_key_byte(b) {
                return self.push(&[b], committing);
            }
            if b == b':' {
                g.in_key = false;
                return self.push(b"\":", committing);
            }
            return false;
        }
        if g.key_pos && is_key_byte(b) {
            g.key_pos = false;
            g.in_key = true;
            return self.push(&[b'"', b], committing);
        }
        match b {
            b'{' => {
                g.stack.push(b'{');
                g.key_pos = true;
            }
            b'[' => g.stack.push(b'['),
            b'}' | b']' => {
                g.stack.pop();
                g.key_pos = false;
            }
            b',' => g.key_pos = g.stack.last() == Some(&b'{'),
            b'"' => {
                g.in_json_str = true;
                g.key_pos = false;
            }
            b' ' | b'\t' | b'\n' | b'\r' => {}
            _ => g.key_pos = false,
        }
        self.push(&[b], committing)
    }

    /// One byte of a delimited string's content, escaped for JSON.
    fn push_content(&mut self, b: u8, committing: bool) -> bool {
        match b {
            b'"' => self.push(b"\\\"", committing),
            b'\\' => self.push(b"\\\\", committing),
            b'\n' => self.push(b"\\n", committing),
            b'\r' => self.push(b"\\r", committing),
            b'\t' => self.push(b"\\t", committing),
            b if b < 0x20 => self.push(format!("\\u{b:04x}").as_bytes(), committing),
            b => self.push(&[b], committing),
        }
    }

    fn is_complete(&self) -> bool {
        self.v.is_complete()
            && self.g4.as_ref().is_none_or(|g| g.pend.is_empty())
            && self.xml.as_ref().is_none_or(|x| x.pend.is_empty())
    }

    fn satisfied(&self) -> bool {
        self.v.satisfied()
    }

    fn relax(&mut self) {
        self.v.relax();
    }

    /// The bytes that complete the value, in the syntax being written.
    fn closing(&self) -> Vec<u8> {
        if let Some(x) = &self.xml {
            return self.xml_closing(x);
        }
        let json = self.v.closing();
        let Some(g) = &self.g4 else {
            return json;
        };
        let mut out = Vec::new();
        let mut rest: &[u8] = &json;
        if g.in_str {
            // The string's closing quote is the delimiter (or the rest of
            // one already begun).
            out.extend_from_slice(&G4_DELIM[g.pend.len().min(G4_DELIM.len())..]);
            rest = rest.strip_prefix(b"\"").unwrap_or(rest);
        } else if g.in_key {
            // The key's closing quote is implicit.
            rest = rest.strip_prefix(b"\"").unwrap_or(rest);
        }
        out.extend_from_slice(rest);
        out
    }
}

impl ArgsDoc {
    /// The bytes that finish Qwen3-Coder's arguments from here, through
    /// `</function>`: the open value closed (a string by its end tag, JSON
    /// by the validator's closing), a half-written key finished with an
    /// empty (string) or `null` value, then the end tag.
    fn xml_closing(&self, x: &Xml) -> Vec<u8> {
        let rest_of_end = |pend: &[u8]| -> Vec<u8> {
            if XML_PARAM_END_NL.starts_with(pend) {
                XML_PARAM_END_NL[pend.len()..].to_vec()
            } else if XML_PARAM_END.starts_with(pend) {
                XML_PARAM_END[pend.len()..].to_vec()
            } else {
                XML_PARAM_END_NL.to_vec()
            }
        };
        // A key being written: the validator's closing is the rest of
        // the key (underscores where it would repeat one), `":null` and
        // the object's `}`.
        let finish_key = |v: &SchemaValidator, key: &[u8], out: &mut Vec<u8>| {
            let json = v.closing();
            let suffix = json.strip_suffix(b"\":null}").unwrap_or(b"");
            let mut full = key.to_vec();
            full.extend_from_slice(suffix);
            out.extend_from_slice(suffix);
            out.push(b'>');
            if !x.key_is_string(&full) {
                out.extend_from_slice(b"null");
            }
            out.extend_from_slice(XML_PARAM_END);
        };
        let mut out = Vec::new();
        match x.state {
            XmlState::Done => return out,
            XmlState::Between { .. } => {
                if x.pend.is_empty() || XML_FUNC_END.starts_with(&x.pend) {
                    out.extend_from_slice(&XML_FUNC_END[x.pend.len()..]);
                    return out;
                }
                out.extend_from_slice(&XML_PARAM[x.pend.len()..]);
                let mut v = self.v.clone();
                v.push(x.separator());
                finish_key(&v, b"", &mut out);
            }
            XmlState::Key => finish_key(&self.v, &x.key, &mut out),
            XmlState::ValueStart => {
                if !x.key_is_string(&x.key) {
                    out.extend_from_slice(b"null");
                }
                out.extend_from_slice(XML_PARAM_END);
            }
            XmlState::Str => out.extend(rest_of_end(&x.pend)),
            XmlState::Raw { any, .. } => {
                if !x.pend.is_empty() && any && self.raw_value_done() {
                    out.extend(rest_of_end(&x.pend));
                } else {
                    // The object's own `}` comes with `</function>`.
                    let json = self.v.closing();
                    out.extend_from_slice(json.strip_suffix(b"}").unwrap_or(&json));
                    out.extend_from_slice(XML_PARAM_END_NL);
                }
            }
        }
        out.extend_from_slice(XML_FUNC_END);
        out
    }
}

/// Whether `pend` could be a delimited string's content here.
fn trial_content(v: &SchemaValidator, pend: &[u8]) -> bool {
    let mut t = v.clone();
    t.push(pend)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn weather() -> ToolSpec {
        ToolSpec {
            name: "get_weather".into(),
            schema: Arc::new(
                Schema::compile(&json!({
                    "type": "object",
                    "properties": {"city": {"type": "string"}, "days": {"type": "integer"}},
                    "required": ["city", "days"]
                }))
                .unwrap(),
            ),
        }
    }

    fn time() -> ToolSpec {
        ToolSpec {
            name: "get_time".into(),
            schema: Arc::new(
                Schema::compile(&json!({
                    "type": "object",
                    "properties": {"timezone": {"type": "string", "enum": ["UTC", "Europe/Paris"]}},
                    "required": ["timezone"]
                }))
                .unwrap(),
            ),
        }
    }

    fn json_frame(args_key: &str, close: &[u8]) -> Vec<Step> {
        let mut s = vec![
            Step::Ws,
            Step::Lit(b"{".to_vec()),
            Step::Ws,
            Step::Lit(b"\"name\"".to_vec()),
            Step::Ws,
            Step::Lit(b":".to_vec()),
            Step::Ws,
            Step::Name { quoted: true },
            Step::Ws,
            Step::Lit(b",".to_vec()),
            Step::Ws,
            Step::Lit(format!("\"{args_key}\"").into_bytes()),
            Step::Ws,
            Step::Lit(b":".to_vec()),
            Step::Ws,
            Step::Args,
            Step::Ws,
            Step::Lit(b"}".to_vec()),
        ];
        if !close.is_empty() {
            s.push(Step::Ws);
            s.push(Step::Lit(close.to_vec()));
        }
        s
    }

    fn qwen() -> CallFormat {
        CallFormat {
            open: b"<tool_call>".to_vec(),
            lead: Vec::new(),
            steps: json_frame("arguments", b"</tool_call>"),
            single: false,
            alt_open: None,
        }
    }

    fn llama() -> CallFormat {
        CallFormat {
            open: Vec::new(),
            lead: b"<|python_tag|>".to_vec(),
            steps: json_frame("parameters", b""),
            single: true,
            alt_open: None,
        }
    }

    fn feed_all(c: &mut ToolCallConstraint, text: &str) -> bool {
        for b in text.bytes() {
            if !c.accepts(&[b]) {
                return false;
            }
            c.commit(&[b]);
        }
        true
    }

    #[test]
    fn free_text_then_a_call_under_its_schema() {
        let mut c = ToolCallConstraint::new(qwen(), vec![weather(), time()], Choice::Auto, None);
        assert!(c.accepts(b"Sure, let me check."));
        assert!(c.accepts_end());
        c.commit(b"Sure. ");
        c.commit(b"<tool_call>");
        assert!(c.in_call());
        assert!(!c.accepts_end());
        assert!(c.accepts(b"\n{\"name\": \"get_"));
        // A name that is no offered tool: under `auto` the call is let go
        // as text (the reference reports it so), not bent into one.
        let mut other = c.clone();
        other.commit(b"\n{\"name\": \"math");
        assert!(!other.in_call());
        assert!(other.accepts_end());
        c.commit(b"\n{\"name\": \"get_weather\", \"arguments\": ");
        // The weather tool's schema, not the time tool's.
        assert!(!c.accepts(b"{\"city\": 5"));
        assert!(c.accepts(b"{\"days\": 5"));
        c.commit(b"{\"city\": \"Paris\"");
        // `days` is required.
        assert!(!c.accepts(b"}"));
        c.commit(b", \"days\": 2");
        assert!(!c.accepts(b", \"days\": 3"));
        assert!(!c.accepts(b".5"));
        // `}}` closes the arguments and the frame in one token.
        assert!(c.accepts(b"}}\n</tool_call>"));
        c.commit(b"}}");
        assert!(!c.accepts(b"x"));
        c.commit(b"\n</tool_call>");
        assert!(!c.in_call());
        assert!(c.accepts_end());
        assert_eq!(c.calls(), 1);
        assert!(c.calls_satisfied());
        // A second call.
        assert!(feed_all(
            &mut c,
            "\n<tool_call>\n{\"name\": \"get_time\", \"arguments\": {\"timezone\": \"UTC\"}}\n</tool_call>"
        ));
        assert_eq!(c.calls(), 2);
        assert!(!c.is_complete());
    }

    #[test]
    fn a_bare_call_is_the_whole_reply() {
        let mut c = ToolCallConstraint::new(llama(), vec![weather()], Choice::Auto, None);
        assert!(c.accepts(b"  "));
        c.commit(b"\n");
        assert!(c.accepts(b"{\"name\""));
        // An object that is no call is text.
        let mut other = c.clone();
        other.commit(b"{\"answer\": 42}");
        assert!(!other.in_call() && !other.is_complete());
        assert!(feed_all(
            &mut c,
            "{\"name\": \"get_weather\", \"parameters\": {\"city\": \"Paris\", \"days\": 1}}"
        ));
        assert!(c.is_complete());
        assert!(!c.accepts(b"\n"));
        assert!(c.accepts_end());

        // Text first: never a call.
        let mut c = ToolCallConstraint::new(llama(), vec![weather()], Choice::Auto, None);
        c.commit(b"The weather ");
        assert!(c.accepts(b"{\"name\": 7"));
        assert!(!c.in_call());

        // The lead marker, then the call.
        let mut c = ToolCallConstraint::new(llama(), vec![weather()], Choice::Auto, None);
        c.commit(b"<|python_tag|>");
        assert!(c.accepts(b"{\"name\": \"get_weather\""));
        c.commit(b"{\"name\": \"get_");
        assert!(c.in_call());
        // From here the parameters schema holds.
        c.commit(b"weather\", \"parameters\": ");
        assert!(!c.accepts(b"{\"city\": 5"));
    }

    #[test]
    fn required_and_named_choices_force_the_call() {
        let c = ToolCallConstraint::new(qwen(), vec![weather(), time()], Choice::Required, None);
        assert!(!c.accepts(b"Sure"));
        assert!(!c.accepts_end());
        assert!(c.accepts(b"<tool_call>"));
        assert!(c.accepts(b"\n<tool_"));
        // Required: a name that is no offered tool is refused, not let go.
        let mut r = c.clone();
        r.commit(b"<tool_call>\n{\"name\": \"get_");
        assert!(!r.accepts(b"x"));
        assert!(r.in_call());
        let mut c =
            ToolCallConstraint::new(qwen(), vec![weather(), time()], Choice::Named(1), None);
        c.commit(b"<tool_call>\n{\"name\": \"get_");
        assert!(!c.accepts(b"weather"));
        assert!(c.accepts(b"time\""));
        let c = ToolCallConstraint::new(llama(), vec![weather()], Choice::Required, None);
        assert!(!c.accepts(b"Sure"));
        assert!(c.accepts(b"{"));
    }

    #[test]
    fn the_gate_holds_until_the_reasoning_ends() {
        let mut c =
            ToolCallConstraint::new(qwen(), vec![weather()], Choice::Required, Some(b"</think>"));
        assert!(c.accepts(b"I should call <tool_call> maybe"));
        c.commit(b"thinking </th");
        assert!(!c.accepts(b"ink>Sure"));
        assert!(c.accepts(b"ink>\n\n<tool_call>"));
        c.commit(b"ink>");
        assert!(!c.accepts(b"Sure"));
    }

    #[test]
    fn a_call_is_closed_within_the_budget() {
        let mut c = ToolCallConstraint::new(qwen(), vec![weather()], Choice::Auto, None);
        c.commit(b"<tool_call>\n{\"name\": \"get_weather\", \"arguments\": {\"city\": \"Pa");
        let close = c.closing();
        assert_eq!(close, b"\"}}</tool_call>");
        c.set_budget(close.len() + FORCE_CLOSE_MARGIN);
        assert!(c.force_closed().is_some());
        assert!(!c.accepts(b"ris"));
        assert!(c.accepts(b"\"}"));
        c.commit(b"\"}}");
        c.commit(b"</tool_call>");
        assert!(!c.in_call());
        assert!(!c.calls_satisfied(), "days was never written");
        assert!(c.budget_shaped());

        // No room: the call is not opened.
        let mut c = ToolCallConstraint::new(qwen(), vec![weather()], Choice::Auto, None);
        c.set_budget(10);
        assert!(!c.accepts(b"<tool_call>"));
        assert!(c.accepts(b"Sure"));
    }

    #[test]
    fn bare_names_end_at_the_first_byte_that_cannot_extend_them() {
        let format = CallFormat {
            open: b"<|tool_call>".to_vec(),
            lead: Vec::new(),
            steps: vec![
                Step::Lit(b"call:".to_vec()),
                Step::Name { quoted: false },
                Step::Args,
                Step::Lit(b"<tool_call|>".to_vec()),
            ],
            single: false,
            alt_open: None,
        };
        let mut c = ToolCallConstraint::new(format, vec![weather(), time()], Choice::Auto, None);
        c.commit(b"<|tool_call>call:get_");
        assert!(!c.accepts(b"weather("));
        assert!(c.accepts(b"weather{"));
        assert!(c.accepts(b"time{\"timezone\""));
        assert!(feed_all(&mut c, "time{\"timezone\": \"UTC\"}<tool_call|>"));
        assert_eq!(c.calls(), 1);
    }

    fn gemma() -> CallFormat {
        CallFormat {
            open: b"<|tool_call>".to_vec(),
            lead: Vec::new(),
            steps: vec![
                Step::Lit(b"call:".to_vec()),
                Step::Name { quoted: false },
                Step::GemmaArgs,
                Step::Lit(b"<tool_call|>".to_vec()),
            ],
            single: false,
            alt_open: None,
        }
    }

    /// Gemma 4's own argument syntax is held to the schema as the JSON it
    /// stands for: bare keys, `<|"|>` strings (with quotes and `<` inside
    /// them), numbers.
    #[test]
    fn gemma4_arguments_are_checked_as_json() {
        let mut c = ToolCallConstraint::new(gemma(), vec![weather(), time()], Choice::Auto, None);
        c.commit(b"Sure.<|tool_call>call:get_weather{");
        assert!(c.accepts(b"city:"));
        c.commit(b"city:");
        // `days`-like content: a string must open with the delimiter.
        assert!(!c.accepts(b"Paris"));
        assert!(c.accepts(b"<|\"|>"));
        assert!(c.accepts(b"<|"));
        c.commit(b"<|\"|>a \"b\" <c> ");
        assert_eq!(c.closing(), b"<|\"|>}<tool_call|>".to_vec());
        c.commit(b"<|\"|>,days:");
        assert!(!c.accepts(b"<|\"|>"), "days is an integer");
        assert!(!c.accepts(b"2.5"));
        c.commit(b"2}");
        assert!(c.accepts(b"<tool_call|>"));
        c.commit(b"<tool_call|>");
        assert_eq!(c.calls(), 1);
        assert!(c.calls_satisfied());
        // The delimiter is a marker the frame expects; another control
        // token is not.
        let mut c = ToolCallConstraint::new(gemma(), vec![weather()], Choice::Auto, None);
        c.commit(b"<|tool_call>call:get_weather{city:");
        assert!(c.accepts_control(b"<|\"|>"));
        assert!(!c.accepts_control(b"<turn|>"));
    }

    fn coder() -> CallFormat {
        CallFormat {
            open: b"<tool_call>".to_vec(),
            lead: Vec::new(),
            steps: vec![
                Step::Ws,
                Step::Lit(b"<function=".to_vec()),
                Step::Name { quoted: false },
                Step::Lit(b">".to_vec()),
                Step::XmlArgs,
                Step::Ws,
                Step::Lit(b"</tool_call>".to_vec()),
            ],
            single: false,
            alt_open: Some((b"<function=".to_vec(), 1)),
        }
    }

    /// A call opened at `<function=` without `<tool_call>` (Qwen3-Coder
    /// does this) is shaped from the name on, as one opened by the marker.
    #[test]
    fn a_call_may_open_at_the_alternate_marker() {
        let mut c = ToolCallConstraint::new(coder(), vec![weather()], Choice::Auto, None);
        assert!(c.accepts(b"<function=get_weather>"));
        c.commit(b"<function=get_");
        assert!(c.in_call());
        // A name that is no tool is let go as text, as after `<tool_call>`.
        let mut other = c.clone();
        other.commit(b"time>");
        assert!(!other.in_call());
        assert!(feed_all(
            &mut c,
            "weather>\n<parameter=city>\nParis\n</parameter>\n<parameter=days>\n2\n</parameter>\n</function>\n</tool_call>"
        ));
        assert_eq!(c.calls(), 1);
        assert!(c.calls_satisfied());
        // Prose that mentions a function that is no tool is let go.
        let mut c = ToolCallConstraint::new(coder(), vec![weather()], Choice::Auto, None);
        c.commit(b"Use <function=my_tool> like so");
        assert!(!c.in_call());
        assert!(c.accepts_end());
    }

    fn edit() -> ToolSpec {
        ToolSpec {
            name: "edit_file".into(),
            schema: Arc::new(
                Schema::compile(&json!({
                    "type": "object",
                    "properties": {
                        "path": {"type": "string"},
                        "patch": {"type": "string"},
                        "lines": {"type": "array", "items": {"type": "integer"}},
                        "opts": {"type": "object", "properties": {"force": {"type": "boolean"}}}
                    },
                    "required": ["path", "patch"],
                    "additionalProperties": false
                }))
                .unwrap(),
            ),
        }
    }

    #[test]
    fn xml_string_keys_are_the_string_properties() {
        let params = json!({"type": "object", "properties": {
            "a": {"type": "string"},
            "b": {"type": ["string", "null"]},
            "c": {"type": ["string", "integer"]},
            "d": {"enum": ["x", "y"]},
            "e": {"type": "integer"},
            "f": {},
            "g": {"const": "k"},
            "h": {"type": "array", "items": {"type": "string"}}
        }});
        let mut keys = xml_string_keys(&params);
        keys.sort();
        assert_eq!(keys, vec!["a", "b", "d", "g"]);
        assert!(xml_string_keys(&json!({"type": "object"})).is_empty());
    }

    /// Qwen3-Coder's calls, as its template writes them, are held to the
    /// schema as the JSON they stand for: string values are raw text
    /// (with newlines, `<`, `]`, quotes and tag-like text inside), other
    /// values JSON, keys only the declared ones, and `</function>` only
    /// once the required keys are in.
    #[test]
    fn qwen3_coder_arguments_are_checked_as_json() {
        let mut c = ToolCallConstraint::new(coder(), vec![weather(), time()], Choice::Auto, None);
        c.commit(b"I'll check.\n<tool_call>");
        assert!(c.in_call());
        assert!(c.accepts(b"\n<function=get_weather>\n<parameter=city>\nParis\n</parameter>\n"));
        // A made-up function is let go under `auto`.
        let mut other = c.clone();
        other.commit(b"\n<function=math");
        assert!(!other.in_call());
        c.commit(b"\n<function=get_weather>\n");
        // `days` is required: the function may not end yet.
        assert!(!c.accepts(b"</function>"));
        c.commit(b"<parameter=city>\nNew York\n</parameter>\n<parameter=days>\n");
        assert!(!c.accepts(b"two"), "days is an integer");
        assert!(!c.accepts(b"2.5"));
        assert!(!c.accepts(b"\n</parameter>"), "no value yet");
        c.commit(b"2");
        assert!(c.accepts(b"\n</parameter>\n</function>\n</tool_call>"));
        assert!(c.accepts(b"</parameter></function></tool_call>"));
        c.commit(b"\n</parameter>\n</function>\n</tool_call>");
        assert!(!c.in_call());
        assert_eq!(c.calls(), 1);
        assert!(c.calls_satisfied());
        // A second call, its value from an enum.
        let mut d = c.clone();
        assert!(!d.accepts(b"\n<tool_call>\n<function=get_time>\n<parameter=timezone>\nMars\n"));
        assert!(feed_all(
            &mut d,
            "\n<tool_call>\n<function=get_time>\n<parameter=timezone>\nUTC\n</parameter>\n</function>\n</tool_call>"
        ));
        assert_eq!(d.calls(), 2);

        // Free text in a string value: newlines, `<`, `]`, quotes, a tag
        // that is not the end tag, a trailing newline of its own.
        let mut c = ToolCallConstraint::new(coder(), vec![edit()], Choice::Required, None);
        let call = "<tool_call>\n<function=edit_file>\n<parameter=path>\nsrc/a b.rs\n</parameter>\n<parameter=patch>\nif a < b && v[0] == ']' {\n    say(\"<parameter=x>\");\n}\n</param\n\n</parameter>\n<parameter=lines>\n[1, 2,\n 3]\n</parameter>\n<parameter=opts>\n{\"force\": true}\n</parameter>\n</function>\n</tool_call>";
        assert!(feed_all(&mut c, call), "{:?}", c.phase);
        assert_eq!(c.calls(), 1);
        assert!(c.calls_satisfied());
        // A value of the wrong kind is refused inside JSON values too.
        let mut c = ToolCallConstraint::new(coder(), vec![edit()], Choice::Auto, None);
        c.commit(b"<tool_call>\n<function=edit_file>\n<parameter=lines>\n[1, ");
        assert!(!c.accepts(b"\"x\""));
        assert!(!c.accepts(b"\n</parameter>"), "the array is open");
        let mut k = ToolCallConstraint::new(coder(), vec![edit()], Choice::Auto, None);
        k.commit(b"<tool_call>\n<function=edit_file>\n");
        assert!(!k.accepts(b"<parameter=zone>"), "not a property");
        assert!(k.accepts(b"<parameter=path>"));
        // Control tokens are not argument text.
        assert!(!c.accepts_control(b"</tool_call>"));
    }

    /// A call cut short by the budget is finished in the XML syntax, from
    /// every point inside it, and the result reads as a complete frame.
    #[test]
    fn qwen3_coder_calls_are_closed_from_anywhere() {
        let call = "<tool_call>\n<function=edit_file>\n<parameter=path>\na<b\n</parameter>\n<parameter=lines>\n[1, 2]\n</parameter>\n<parameter=patch>\nx\n</parameter>\n</function>\n</tool_call>";
        let start = "<tool_call>".len();
        for cut in start..call.len() {
            let mut c = ToolCallConstraint::new(coder(), vec![edit()], Choice::Auto, None);
            c.commit(&call.as_bytes()[..cut]);
            let close = c.closing();
            c.set_budget(close.len() + FORCE_CLOSE_MARGIN);
            assert!(
                c.accepts(&close),
                "cut {cut} ({:?}): closing {:?} refused",
                &call[..cut],
                String::from_utf8_lossy(&close)
            );
            c.commit(&close);
            assert!(
                !c.in_call() && c.calls() == 1,
                "cut {cut} ({:?}): closing {:?} left the call open",
                &call[..cut],
                String::from_utf8_lossy(&close)
            );
        }
    }

    fn mistral() -> CallFormat {
        CallFormat {
            open: b"[TOOL_CALLS]".to_vec(),
            lead: Vec::new(),
            steps: vec![
                Step::Name { quoted: false },
                Step::Lit(b"[ARGS]".to_vec()),
                Step::Args,
            ],
            single: false,
            alt_open: None,
        }
    }

    /// Mistral's `[TOOL_CALLS]NAME[ARGS]{…}`: the bare name ends at the
    /// `[ARGS]` control token once it is a whole offered name (not
    /// before, and no other control token), the arguments are held to
    /// the schema, the call ends with its object (no close marker), and
    /// another call or the reply's end may follow.
    #[test]
    fn mistral_calls_end_their_name_at_the_args_marker() {
        let mut c = ToolCallConstraint::new(mistral(), vec![weather(), time()], Choice::Auto, None);
        assert!(c.accepts_control(b"[TOOL_CALLS]"));
        c.commit(b"[TOOL_CALLS]");
        assert!(c.in_call());
        c.commit(b"get_");
        assert!(!c.accepts_control(b"[ARGS]"), "get_ is no tool");
        c.commit(b"time");
        assert!(c.accepts_control(b"[ARGS]"));
        assert!(!c.accepts_control(b"[TOOL_CALLS]"));
        assert!(!c.accepts_control(b"</s>"));
        c.commit(b"[ARGS]");
        assert!(!c.accepts(b"{\"timezone\": \"Mars\""));
        assert!(!c.accepts_end());
        c.commit(b"{\"timezone\": \"UTC\"}");
        assert!(!c.in_call());
        assert!(c.accepts_end());
        assert_eq!(c.calls(), 1);
        // A second call right after the first.
        assert!(c.accepts_control(b"[TOOL_CALLS]"));
        c.commit(b"[TOOL_CALLS]get_weather");
        assert_eq!(c.closing(), b"[ARGS]{}".to_vec());
        assert!(feed_all(&mut c, "[ARGS]{\"city\": \"Paris\", \"days\": 2}"));
        assert_eq!(c.calls(), 2);
        assert!(c.calls_satisfied());
        // Forced: the frame from the first byte.
        let mut c =
            ToolCallConstraint::new(mistral(), vec![weather(), time()], Choice::Named(1), None);
        assert!(!c.accepts(b"Sure"));
        assert!(c.accepts_control(b"[TOOL_CALLS]"));
        assert!(feed_all(
            &mut c,
            "[TOOL_CALLS]get_time[ARGS]{\"timezone\": \"Europe/Paris\"}"
        ));
        assert!(c.accepts_end());
    }
}
