//! Output constraints the generation loop consults per token.
//!
//! An [`OutputConstraint`] wraps a [`JsonValidator`] with an optional
//! *gate*: a byte sequence the reply must contain before the constraint
//! applies. Reasoning models emit `<think>…</think>` ahead of their
//! answer, and `format: "json"` should shape the answer, not the
//! thinking, so the constraint waits for the closing tag. While gated,
//! any token is accepted unless it completes the marker with bytes the
//! validator refuses; bytes after the marker (typically the newlines
//! that follow `</think>`) are fed to the validator.
//!
//! ## The budget
//!
//! A reply that runs out of tokens mid-value is not JSON. The loop tells
//! the constraint how many tokens it may still sample
//! ([`OutputConstraint::set_budget`]), and the constraint keeps the
//! value closable within that budget:
//!
//! - Every candidate token must leave the closing sequence
//!   ([`OutputConstraint::closing`]) no longer than the tokens left after
//!   it, counting one token per byte. With a single-byte token for each
//!   byte (byte-level and byte-fallback vocabularies have them), that
//!   count is an upper bound on the tokens the close needs. A token
//!   that lengthens the close (a `,` that owes a key, a `[` that owes a
//!   `]`) must also leave the budget outside forced mode, so the model
//!   stops opening things it will not have room to fill.
//! - Once the budget is within [`FORCE_CLOSE_MARGIN`] tokens of the
//!   closing sequence, the close is *forced*: only tokens that spell the
//!   next bytes of the closing sequence are accepted, and the value is
//!   complete when it has been spelled. The model still picks which
//!   token spells them (`"}` as one token, or `"` then `}`).
//!
//! A reply the budget shaped (the close was forced, or a token the model
//! could have taken was refused for lack of room) is reported as
//! `length`: [`OutputConstraint::budget_shaped`] says so, and
//! [`OutputConstraint::force_closed`] how many bytes a forced close added.
//! A reply that finished on its own with room to spare stays `stop`.
//!
//! ## A schema
//!
//! [`OutputConstraint::schema`] adds the typed layer of [`crate::schema`]
//! on top of the syntactic one: a byte must be valid JSON *and* fit the
//! schema. The budget's close stays syntactic — the shortest valid JSON,
//! not the shortest valid instance, since a missing required value has
//! no honest spelling — so a forced close may leave the schema; the
//! reply is then valid JSON, reported `length`, and
//! [`OutputConstraint::schema_satisfied`] says `false`.

use std::cell::Cell;
use std::sync::Arc;

use crate::schema::{Schema, SchemaValidator as Doc};

/// Tokens of slack kept beyond the closing sequence's own length (in
/// bytes) before the close is forced. The byte count already bounds the
/// tokens needed, so this is headroom, not a correction.
pub const FORCE_CLOSE_MARGIN: usize = 4;

#[derive(Debug, Clone)]
pub struct OutputConstraint {
    json: Doc,
    /// Bytes to wait for before the validator applies.
    gate: Option<Vec<u8>>,
    /// Recent committed bytes, kept while gated to spot the marker
    /// across token boundaries.
    tail: Vec<u8>,
    /// Tokens the loop may still sample, the next one included; `None`
    /// until the loop says (no budget check).
    remaining: Option<usize>,
    /// Once the close is forced: the bytes it still owes.
    forced: Option<Vec<u8>>,
    /// Bytes committed while forced.
    forced_bytes: usize,
    /// Set when the budget refused a token the grammar allowed: the
    /// sampler asks about tokens in probability order and only those it
    /// could take, so the budget changed what this reply said. A `Cell`
    /// because [`accepts`](Self::accepts) is a query.
    shaped: Cell<bool>,
}

impl OutputConstraint {
    fn with_gate(json: Doc, gate: Option<Vec<u8>>) -> Self {
        Self {
            json,
            gate,
            tail: Vec::new(),
            remaining: None,
            forced: None,
            forced_bytes: 0,
            shaped: Cell::new(false),
        }
    }

    /// The reply must be a JSON object from its first byte.
    pub fn json() -> Self {
        Self::with_gate(Doc::json(), None)
    }

    /// The reply must be a JSON object after `marker` has appeared
    /// (e.g. `</think>`); text before it is unconstrained.
    pub fn json_after(marker: &[u8]) -> Self {
        Self::with_gate(Doc::json(), Some(marker.to_vec()))
    }

    /// The reply must be a JSON value `schema` admits, from its first
    /// byte.
    pub fn schema(schema: Arc<Schema>) -> Self {
        Self::with_gate(Doc::schema(schema), None)
    }

    /// As [`Self::schema`], once `marker` has appeared (the same gate
    /// [`Self::json_after`] waits behind).
    pub fn schema_after(schema: Arc<Schema>, marker: &[u8]) -> Self {
        Self::with_gate(Doc::schema(schema), Some(marker.to_vec()))
    }

    /// The schema this constraint enforces, if any.
    pub fn schema_ref(&self) -> Option<&Arc<Schema>> {
        self.json.schema_ref()
    }

    /// Under a schema: `Some(true)` once the value is complete and every
    /// byte of it was inside the schema; `Some(false)` otherwise (not
    /// complete, or a forced close or the sampler's last resort left
    /// it). `None` without a schema.
    pub fn schema_satisfied(&self) -> Option<bool> {
        self.json.schema_ref()?;
        Some(self.gate.is_none() && self.json.satisfied())
    }

    /// Whether the validator is currently shaping tokens (the gate, if
    /// any, has been passed).
    pub fn active(&self) -> bool {
        self.gate.is_none()
    }

    /// Tell the constraint how many tokens the loop may still sample,
    /// counting the one about to be picked. Call before each pick. When
    /// the budget no longer comfortably covers the closing sequence, the
    /// close is forced from here on.
    pub fn set_budget(&mut self, remaining: usize) {
        self.remaining = Some(remaining);
        if self.forced.is_some() || self.is_complete() {
            return;
        }
        let close = self.closing();
        if remaining <= close.len() + FORCE_CLOSE_MARGIN {
            self.json.relax();
            self.forced = Some(close);
        }
    }

    /// Forget the budget: no per-token check, no forced close (until the
    /// next [`set_budget`](Self::set_budget)). For a vocabulary that
    /// cannot spell the current closing sequence one byte per token,
    /// where forcing it could not succeed. A close already forced stays
    /// forced.
    pub fn clear_budget(&mut self) {
        self.remaining = None;
    }

    /// The bytes that complete the value from here: while gated, the
    /// rest of the marker and then `{}`.
    pub fn closing(&self) -> Vec<u8> {
        match &self.gate {
            None => self.json.closing(),
            Some(marker) => {
                // The longest tail of what was written that could still
                // be the marker's start.
                let k = (1..marker.len())
                    .rev()
                    .find(|&k| self.tail.ends_with(&marker[..k]))
                    .unwrap_or(0);
                let mut out = marker[k..].to_vec();
                out.extend_from_slice(&self.json.closing());
                out
            }
        }
    }

    /// Whether a token decoding to `bytes` may come next. Empty tokens
    /// are refused while active: they make no progress and a model
    /// could emit them forever.
    pub fn accepts(&self, bytes: &[u8]) -> bool {
        if let Some(close) = &self.forced {
            return !bytes.is_empty() && close.starts_with(bytes);
        }
        let closable_within = |close_len: usize| match self.remaining {
            // After this token, `r - 1` remain for the close: it must fit,
            // and a token that lengthens the close (a `,` that owes a key,
            // a `{"` that owes a value) must also leave the value outside
            // forced mode, or the close would have to invent what the
            // token opened (`"":null`). The cheap test first: far from the
            // end of the budget it settles the question.
            Some(r) => {
                close_len < r
                    && (close_len + FORCE_CLOSE_MARGIN < r - 1 || close_len <= self.closing().len())
            }
            None => true,
        };
        let close_after = match &self.gate {
            None => {
                if bytes.is_empty() {
                    return false;
                }
                let mut trial = self.json.clone();
                if !trial.push(bytes) {
                    return false;
                }
                trial.closing().len()
            }
            Some(_) => {
                let mut trial = self.clone();
                if !trial.apply(bytes, false) {
                    return false;
                }
                trial.closing().len()
            }
        };
        let fits = closable_within(close_after);
        if !fits {
            self.shaped.set(true);
        }
        fits
    }

    /// Record a token the loop emitted. Returns [`is_complete`].
    ///
    /// [`is_complete`]: OutputConstraint::is_complete
    pub fn commit(&mut self, bytes: &[u8]) -> bool {
        self.apply(bytes, true);
        if self.forced.is_some() {
            self.forced_bytes += bytes.len();
            self.forced = Some(self.closing());
        }
        self.is_complete()
    }

    /// Feed `bytes` through the gate and the validator; `false` when the
    /// validator refused some byte. `committing`: the bytes are going out
    /// regardless, so a schema that refuses one stops checking instead.
    fn apply(&mut self, bytes: &[u8], committing: bool) -> bool {
        let feed = |doc: &mut Doc, b: &[u8]| {
            if committing {
                doc.commit(b)
            } else {
                doc.push(b)
            }
        };
        match self.gate.take() {
            None => feed(&mut self.json, bytes),
            Some(marker) => {
                self.tail.extend_from_slice(bytes);
                if let Some(at) = find(&self.tail, &marker) {
                    let rest = self.tail[at + marker.len()..].to_vec();
                    self.tail.clear();
                    feed(&mut self.json, &rest)
                } else {
                    // Keep only what could still be the marker's start.
                    let keep = marker.len().saturating_sub(1);
                    if self.tail.len() > keep {
                        self.tail.drain(..self.tail.len() - keep);
                    }
                    self.gate = Some(marker);
                    true
                }
            }
        }
    }

    /// True once the constrained value is complete; the loop should end
    /// the reply here as if EOS had been sampled.
    pub fn is_complete(&self) -> bool {
        self.gate.is_none() && self.json.is_complete()
    }

    /// `Some(bytes the close added)` once the close has been forced by
    /// the budget; `None` for a reply the model ended on its own.
    pub fn force_closed(&self) -> Option<usize> {
        self.forced.as_ref().map(|_| self.forced_bytes)
    }

    /// True once the budget changed the reply: the close was forced, or
    /// a token the grammar allowed and the sampler could have taken was
    /// refused because the budget could not have closed what it opened.
    /// Such a reply is valid JSON but not the one the model would have
    /// written with room; the loop reports it as `length`.
    pub fn budget_shaped(&self) -> bool {
        self.forced.is_some() || self.shaped.get()
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ungated_constraint_shapes_from_the_first_byte() {
        let mut c = OutputConstraint::json();
        assert!(c.active());
        assert!(c.accepts(b"{"));
        assert!(!c.accepts(b"Sure"));
        assert!(!c.accepts(b""));
        assert!(!c.commit(b"{\"a\":"));
        assert!(c.accepts(b" 1"));
        assert!(c.commit(b"1}"));
        assert!(c.is_complete());
        assert!(!c.accepts(b"\n"));
    }

    #[test]
    fn gated_constraint_waits_for_the_marker() {
        let mut c = OutputConstraint::json_after(b"</think>");
        assert!(!c.active());
        assert!(c.accepts(b"Let me think"));
        c.commit(b"Let me think about it.\n</th");
        assert!(!c.active());
        // Marker completes across the token boundary; the bytes after
        // it reach the validator.
        c.commit(b"ink>\n\n{\"ok\"");
        assert!(c.active());
        assert!(!c.accepts(b"x"));
        assert!(c.accepts(b": true"));
        assert!(c.commit(b": true}"));
    }

    #[test]
    fn gated_tail_stays_bounded() {
        let mut c = OutputConstraint::json_after(b"</think>");
        for _ in 0..1000 {
            c.commit(b"thinking thinking ");
        }
        assert!(c.tail.len() < 8);
        assert!(!c.active());
    }

    /// A token that completes the marker is held to the validator for
    /// the bytes after it.
    #[test]
    fn a_token_finishing_the_marker_must_start_valid_json() {
        let mut c = OutputConstraint::json_after(b"</think>");
        c.commit(b"hmm </th");
        assert!(!c.accepts(b"ink>Sure"));
        assert!(c.accepts(b"ink>\n{"));
        assert!(c.accepts(b"inking"));
    }

    /// A stand-in for a model that would ramble inside a string for
    /// ever: at every step it prefers the ramble, then the closers, then
    /// single bytes. `vocab` is its token list in preference order.
    fn run(mut c: OutputConstraint, vocab: &[&[u8]], budget: usize) -> (Vec<u8>, OutputConstraint) {
        let mut out = Vec::new();
        for left in (1..=budget).rev() {
            c.set_budget(left);
            let tok = vocab.iter().find(|t| c.accepts(t)).unwrap_or_else(|| {
                panic!("no token fits after {:?}", String::from_utf8_lossy(&out))
            });
            out.extend_from_slice(tok);
            if c.commit(tok) {
                break;
            }
        }
        (out, c)
    }

    fn all_bytes() -> Vec<Vec<u8>> {
        (0x20u8..0x7f).map(|b| vec![b]).collect()
    }

    #[test]
    fn a_rambling_reply_is_closed_within_its_budget() {
        let singles = all_bytes();
        let mut vocab: Vec<&[u8]> = vec![
            b"{\"summary\": \"",
            b"Here's the corrected JSON output",
            b" and",
            b"\"}",
        ];
        vocab.extend(singles.iter().map(|v| v.as_slice()));
        // Budgets stay under the string cap (4096 bytes, 128 rambles),
        // which would otherwise end the string first.
        for budget in [3, 4, 5, 8, 12, 40, 100] {
            let (out, c) = run(OutputConstraint::json(), &vocab, budget);
            let text = String::from_utf8(out).unwrap();
            let v: serde_json::Value = serde_json::from_str(&text)
                .unwrap_or_else(|e| panic!("budget {budget}: {text:?}: {e}"));
            assert!(v.is_object());
            assert!(c.is_complete());
            assert!(c.force_closed().is_some(), "budget {budget}: {text:?}");
        }
    }

    /// Nested containers and a pending escape: the per-token check keeps
    /// the growing close within the budget, then the close is spelled.
    #[test]
    fn deep_nesting_is_closed_within_its_budget() {
        let singles = all_bytes();
        let mut vocab: Vec<&[u8]> = vec![b"{\"a\":[[{\"b\":[\"x\\u00", b"[[[[", b"\\u"];
        vocab.extend(singles.iter().map(|v| v.as_slice()));
        for budget in [3, 6, 10, 16, 24, 32, 64] {
            let (out, c) = run(OutputConstraint::json(), &vocab, budget);
            assert!(out.len() <= budget * 20);
            let text = String::from_utf8(out).unwrap();
            serde_json::from_str::<serde_json::Value>(&text)
                .unwrap_or_else(|e| panic!("budget {budget}: {text:?}: {e}"));
            assert!(c.is_complete(), "budget {budget}: {text:?}");
        }
    }

    /// A budget too small even for `{}` cannot be met; the constraint
    /// still offers the start of the close.
    #[test]
    fn a_one_token_budget_forces_the_start_of_the_close() {
        let mut c = OutputConstraint::json();
        c.set_budget(1);
        assert!(c.accepts(b"{"));
        assert!(c.accepts(b"{}"));
        assert!(!c.accepts(b"{\""));
        assert!(c.commit(b"{}"));
        assert_eq!(c.force_closed(), Some(2));
    }

    /// Near the end of the budget, a token that would owe more closing
    /// bytes (a new key, a new element, a nested value) is refused, while
    /// content and closers are still taken: the model finishes what it
    /// has open instead of the close inventing a key.
    #[test]
    fn near_the_end_nothing_new_is_opened() {
        let mut c = OutputConstraint::json();
        c.commit(b"{\"a\": \"x\"");
        assert_eq!(c.closing(), b"}");
        // 8 left: `,` would owe `"":null}` (8) → forced at once. Refused.
        c.set_budget(8);
        assert!(c.force_closed().is_none());
        assert!(!c.accepts(b","));
        assert!(!c.accepts(b", \"b"));
        assert!(c.accepts(b" "));
        assert!(c.accepts(b"}"));
        // With room, the same `,` is fine.
        c.set_budget(40);
        assert!(c.accepts(b","));
        // Inside a string, content never grows the close.
        let mut s = OutputConstraint::json();
        s.commit(b"{\"a\": \"x");
        s.set_budget(7);
        assert!(s.force_closed().is_none());
        assert!(s.accepts(b"more words"));
        assert!(!s.accepts(b"\", \"b"), "a new key");
    }

    /// Plenty of budget: nothing is forced and the model's own ending
    /// is not reported as a forced one.
    #[test]
    fn a_roomy_budget_forces_nothing() {
        let mut c = OutputConstraint::json();
        c.set_budget(100);
        assert!(c.accepts(b"{\"a\": [[[[[["));
        c.commit(b"{\"a\": 1");
        c.set_budget(99);
        assert!(c.commit(b"}"));
        assert_eq!(c.force_closed(), None);
    }

    /// The forced close refuses anything but the next closing bytes, and
    /// counts what it added.
    #[test]
    fn forced_mode_only_admits_the_closing_bytes() {
        let mut c = OutputConstraint::json();
        c.commit(b"{\"list\": [\"ab");
        assert_eq!(c.closing(), b"\"]}");
        c.set_budget(3 + FORCE_CLOSE_MARGIN);
        assert!(c.force_closed().is_some());
        assert!(!c.accepts(b"c"));
        assert!(!c.accepts(b"\","));
        assert!(!c.accepts(b""));
        assert!(c.accepts(b"\""));
        assert!(c.accepts(b"\"]"));
        assert!(c.accepts(b"\"]}"));
        assert!(!c.commit(b"\"]"));
        assert!(c.commit(b"}"));
        assert_eq!(c.force_closed(), Some(3));
    }

    /// While gated, the close finishes the marker and gives `{}`.
    #[test]
    fn a_gated_reply_is_closed_through_the_marker() {
        let mut c = OutputConstraint::json_after(b"</think>");
        c.commit(b"thinking hard </thi");
        assert_eq!(c.closing(), b"nk>{}");
        c.set_budget(3);
        assert!(c.accepts(b"nk>"));
        assert!(!c.accepts(b"ng"));
        c.commit(b"nk>");
        assert!(c.active());
        assert!(c.commit(b"{}"));
        assert_eq!(c.force_closed(), Some(5));
    }
}
