#![forbid(unsafe_code)]

//! Token sampler for the aalpaca inference engine.
//!
//! Given a logits vector over the vocabulary, this picks the next token via
//! the standard pipeline:
//!
//! 1. **Repetition penalty** in logit space, applied once to each distinct
//!    token in the recent history window (llama.cpp's rule).
//! 2. **Greedy short-circuit** when `temperature <= 0` (or NaN): return
//!    argmax, consuming no randomness.
//! 3. **Temperature scaling**: divide each logit by `temperature`.
//! 4. **Softmax → probabilities**.
//! 5. **Rank** by probability descending (lower id first on a tie).
//! 6. **Top-k** truncation (`top_k == 0` → no filter).
//! 7. **Top-p** (nucleus) cumulative truncation (`top_p >= 1.0` → no filter).
//! 8. **Min-p** truncation relative to the top probability (`min_p == 0` → no filter).
//!
//! Steps 5–8 never sort the whole vocabulary when a truncation is on:
//! top-k is a selection pass and a sort of `k`, top-p and min-p a
//! threshold pass and a sort of the few that pass it
//! ([`threshold_candidates`]). The kept list is the full sort's, entry
//! for entry, so the draw is too.
//! 9. **Renormalize** over the kept set.
//! 10. **Categorical sample** with the seeded RNG.
//!
//! The [`Sampler`] owns a [`rng::Rng`] and a history ring buffer so that
//! sequential calls within a single generation are coherent.

use std::cmp::Ordering;
use std::collections::VecDeque;

pub mod constraint;
pub mod json;
pub mod probe;
pub mod rng;
pub mod schema;
pub mod tool_call;

pub use constraint::OutputConstraint;
pub use json::JsonValidator;
pub use probe::{LogitProbe, ProbeRow};
pub use rng::Rng;
pub use schema::{Schema, SchemaError};
pub use tool_call::ToolCallConstraint;

/// Parameters that govern the sampler's behavior. Defaults are sensible for
/// chat workloads.
#[derive(Debug, Clone)]
pub struct SamplerParams {
    /// Logit divisor. `0.0` (or anything not above zero) means greedy:
    /// deterministic argmax, no randomness drawn.
    pub temperature: f32,
    /// Keep only the top `k` tokens. `0` disables.
    pub top_k: u32,
    /// Keep tokens whose cumulative probability is ≤ `top_p`. `1.0` disables.
    pub top_p: f32,
    /// Drop tokens whose probability is below `min_p * top_probability`.
    /// `0.0` disables.
    pub min_p: f32,
    /// Multiplicative penalty in logit space for tokens in the history window.
    /// `1.0` disables.
    pub repetition_penalty: f32,
    /// How many most-recent tokens count for repetition penalty.
    pub repetition_window: usize,
    /// RNG seed. Same `(seed, params, logits, history)` → same token.
    pub seed: u64,
    /// Diagnostic: record the top logits of every row sampled
    /// ([`LogitProbe`]); `None` (the default) records nothing.
    pub probe: Option<LogitProbe>,
}

impl Default for SamplerParams {
    fn default() -> Self {
        Self {
            temperature: 0.7,
            top_k: 40,
            top_p: 0.9,
            min_p: 0.0,
            repetition_penalty: 1.0,
            repetition_window: 64,
            seed: 0,
            probe: None,
        }
    }
}

impl SamplerParams {
    /// Plain greedy decoding: argmax, no penalty, no truncation.
    pub fn greedy() -> Self {
        Self {
            temperature: 0.0,
            top_k: 0,
            top_p: 1.0,
            min_p: 0.0,
            repetition_penalty: 1.0,
            repetition_window: 0,
            seed: 0,
            probe: None,
        }
    }

    /// True when these parameters pick the argmax of the logits as
    /// given, whatever the history or seed: greedy, and no repetition
    /// penalty in effect. A caller that can only take the argmax (the
    /// CPU speculative decoder) serves exactly these requests.
    pub fn is_plain_argmax(&self) -> bool {
        is_greedy(self.temperature)
            && (self.repetition_penalty == 1.0 || self.repetition_window == 0)
    }
}

/// Greedy whenever the temperature isn't a positive number: zero by
/// convention, a negative value (which would otherwise invert the
/// distribution) or NaN (which would poison it).
fn is_greedy(temperature: f32) -> bool {
    temperature.partial_cmp(&0.0) != Some(Ordering::Greater)
}

pub struct Sampler {
    params: SamplerParams,
    rng: Rng,
    history: VecDeque<u32>,
    /// The per-call working copy of the logits, kept between calls.
    work: Vec<f32>,
}

impl Sampler {
    pub fn new(params: SamplerParams) -> Self {
        let rng = Rng::from_seed(params.seed);
        Self {
            params,
            rng,
            history: VecDeque::new(),
            work: Vec::new(),
        }
    }

    pub fn params(&self) -> &SamplerParams {
        &self.params
    }

    /// Append a token to the repetition-penalty history, trimming the ring to
    /// `repetition_window`. Callers should record every token produced by the
    /// engine, including the one this sampler just returned.
    pub fn record(&mut self, token: u32) {
        if self.params.repetition_window == 0 {
            return;
        }
        self.history.push_back(token);
        while self.history.len() > self.params.repetition_window {
            self.history.pop_front();
        }
    }

    /// Sample a single token id from a logits vector.
    pub fn sample(&mut self, logits: &[f32]) -> u32 {
        self.sample_where(logits, |_| true)
    }

    /// Sample a token that `accept` allows. Truncation (top-k / top-p /
    /// min-p) runs first and the categorical draw is over the accepted
    /// survivors, so a constraint reshapes the distribution rather than
    /// re-rolling it. If nothing the truncation kept is acceptable, the
    /// most probable acceptable token in the whole vocabulary is taken;
    /// if none is, the unconstrained choice stands so the loop can't
    /// stall.
    ///
    /// `accept` is asked about candidates in probability order and only
    /// until the answer is settled ([`lazy_draw`]): usually a handful of
    /// ids, not every survivor (the whole vocabulary at `top_k = 0`). The
    /// token is the one filtering every survivor first would draw, with
    /// the same seed, bit for bit.
    pub fn sample_where(&mut self, logits: &[f32], accept: impl FnMut(u32) -> bool) -> u32 {
        debug_assert!(!logits.is_empty(), "empty logits");
        if let Some(p) = &self.params.probe {
            p.record(logits);
        }
        // The working copy lives in the sampler: a fresh 0.5 MB vector per
        // token (Llama's 128K vocabulary) cost more than the argmax.
        let mut work = std::mem::take(&mut self.work);
        work.clear();
        work.extend_from_slice(logits);
        let id = self.sample_in(logits, &mut work, accept);
        self.work = work;
        id
    }

    /// [`Self::sample_where`] over `work`, a copy of `logits` it may
    /// overwrite.
    fn sample_in(
        &mut self,
        logits: &[f32],
        work: &mut [f32],
        mut accept: impl FnMut(u32) -> bool,
    ) -> u32 {
        // 1. Repetition penalty in logit space.
        if self.params.repetition_penalty != 1.0 && !self.history.is_empty() {
            apply_repetition_penalty(work, &self.history, self.params.repetition_penalty);
        }

        // 2. Greedy short-circuit.
        if is_greedy(self.params.temperature) {
            return argmax_where(work, &mut accept);
        }

        // 3. Temperature.
        apply_temperature(work, self.params.temperature);

        // 4. Softmax, leaving out the exponentials that cannot change the
        // sum (their probabilities, all under `SKIPPED_BELOW`, read 0).
        let p_max = softmax_skipping(work);

        // 5–8. Rank and truncate (top-k, top-p, min-p), without sorting
        // the vocabulary when a truncation is on. A route that would look
        // under `SKIPPED_BELOW` gets the exact probabilities instead.
        let candidates = match select_candidates(work, p_max, SKIPPED_BELOW, &self.params) {
            Some(c) => c,
            None => {
                let p_max = self.exact_probs(logits, work);
                select_candidates(work, p_max, 0.0, &self.params).expect("exact probabilities")
            }
        };

        // 8b–10. Constraint, renormalisation and the draw, asking `accept`
        // only as far as the draw needs.
        if let Some(id) = lazy_draw(&mut self.rng, &candidates, &mut accept) {
            return id;
        }
        // Nothing kept is acceptable: the whole ranking, exactly.
        self.exact_probs(logits, work);
        let all = ranked(work, 0);
        all.iter()
            .map(|&(id, _)| id)
            .find(|&id| accept(id))
            .unwrap_or_else(|| all.first().map(|&(id, _)| id).unwrap_or(0))
    }

    /// Steps 1, 3 and 4 again from `logits` into `work`, every exponential
    /// computed: the probabilities [`softmax_skipping`] leaves at 0, for
    /// the rare route that needs them. Returns the largest.
    fn exact_probs(&self, logits: &[f32], work: &mut [f32]) -> f32 {
        work.copy_from_slice(logits);
        if self.params.repetition_penalty != 1.0 && !self.history.is_empty() {
            apply_repetition_penalty(work, &self.history, self.params.repetition_penalty);
        }
        apply_temperature(work, self.params.temperature);
        softmax_inplace(work)
    }

    /// [`Self::sample_where`] as it was before the lazy walk: every
    /// survivor filtered through `accept`, then renormalised and drawn,
    /// over candidates from the full ranking ([`select_candidates_full`],
    /// no threshold pass). The reference the lazy walk and the threshold
    /// pass are tested against; not for use.
    #[doc(hidden)]
    pub fn sample_where_filtering(
        &mut self,
        logits: &[f32],
        mut accept: impl FnMut(u32) -> bool,
    ) -> u32 {
        let mut work: Vec<f32> = logits.to_vec();
        if self.params.repetition_penalty != 1.0 && !self.history.is_empty() {
            apply_repetition_penalty(&mut work, &self.history, self.params.repetition_penalty);
        }
        if is_greedy(self.params.temperature) {
            return argmax_where_scan(&mut work, &mut accept);
        }
        apply_temperature(&mut work, self.params.temperature);
        softmax_inplace(&mut work);
        let mut candidates = select_candidates_full(&work, &self.params);
        candidates.retain(|&(id, _)| accept(id));
        if candidates.is_empty() {
            let all = ranked(&work, 0);
            return all
                .iter()
                .map(|&(id, _)| id)
                .find(|&id| accept(id))
                .unwrap_or_else(|| all.first().map(|&(id, _)| id).unwrap_or(0));
        }
        renormalize(&mut candidates);
        sample_categorical(&mut self.rng, &candidates)
    }
}

/// Steps 5–8: the candidates the draw is over, in descending
/// probability. With `top_k > 0` a selection pass keeps the `k` best
/// ([`ranked`]); with `top_k = 0` and top-p or min-p on, a threshold pass
/// keeps the few that can survive ([`threshold_candidates`]); with no
/// truncation at all, or when the threshold pass gives up, the whole
/// vocabulary is sorted. Every route returns [`select_candidates_full`]'s
/// list over the exact probabilities, entry for entry. `p_max` is the
/// largest of `probs`, as the softmax returns it.
///
/// `exact_above`: `probs` is exact at and above this value, and an entry
/// under it may read 0 where its probability is not (0 when every entry is
/// exact, [`SKIPPED_BELOW`] after [`softmax_skipping`]). A route that
/// would have to tell such entries apart (a top-k reaching under it, a
/// threshold under it, or no truncation at all) returns `None`, and the
/// caller asks again with exact probabilities; with `exact_above = 0` the
/// answer is always `Some`.
pub(crate) fn select_candidates(
    probs: &[f32],
    p_max: f32,
    exact_above: f32,
    params: &SamplerParams,
) -> Option<Vec<(u32, f32)>> {
    let top_k = params.top_k as usize;
    let top_p_on = params.top_p < 1.0 && params.top_p > 0.0;
    if top_k > 0 && top_k < probs.len() {
        let mut candidates = ranked(probs, top_k);
        // The k-th best must be exact, and so above every entry that is
        // not: then these are the exact ranking's top k.
        let kth = candidates.last().map_or(0.0, |&(_, p)| p);
        if exact_above > 0.0 && (kth.is_nan() || kth < exact_above) {
            return None;
        }
        if top_p_on {
            apply_top_p(&mut candidates, params.top_p);
        }
        if params.min_p > 0.0 {
            apply_min_p(&mut candidates, params.min_p);
        }
        return Some(candidates);
    }
    if top_p_on || params.min_p > 0.0 {
        match threshold_candidates(probs, p_max, params.top_p, params.min_p, exact_above) {
            Threshold::Kept(mut candidates) => {
                if top_p_on {
                    apply_top_p(&mut candidates, params.top_p);
                }
                if params.min_p > 0.0 {
                    apply_min_p(&mut candidates, params.min_p);
                }
                return Some(candidates);
            }
            Threshold::Inexact => return None,
            Threshold::TooMany => {}
        }
    }
    (exact_above == 0.0).then(|| select_candidates_full(probs, params))
}

/// Steps 5–8 the plain way: rank (the vocabulary, or its top `k` by a
/// selection pass), then top-p, then min-p. The reference
/// [`select_candidates`] is tested against, and its fallback.
pub(crate) fn select_candidates_full(probs: &[f32], params: &SamplerParams) -> Vec<(u32, f32)> {
    let mut candidates = ranked(probs, params.top_k as usize);
    if params.top_p < 1.0 && params.top_p > 0.0 {
        apply_top_p(&mut candidates, params.top_p);
    }
    if params.min_p > 0.0 {
        apply_min_p(&mut candidates, params.min_p);
    }
    candidates
}

/// A threshold pass that would keep more than this many probabilities
/// gives up and the vocabulary is sorted instead: a distribution that
/// flat is rare, and the full sort is always right.
const MAX_SURVIVORS: usize = 4096;

/// The first threshold tried, as a fraction of the top probability, and
/// the factor each retry lowers it by.
const FIRST_THRESHOLD: f32 = 1.0 / 256.0;
const THRESHOLD_STEP: f32 = 1.0 / 64.0;

/// The probabilities top-p (`top_p` in `(0, 1)`) and min-p (`min_p > 0`)
/// can keep, in [`rank_order`]: a prefix of the full ranking long enough
/// that [`apply_top_p`] and [`apply_min_p`] on it give the list they give
/// on the whole ranking. `p_max` is the largest probability (NaN when
/// any is, as the softmax returns it). [`Threshold::TooMany`] (sort the
/// vocabulary) when that prefix would be longer than [`MAX_SURVIVORS`] or
/// the probabilities are NaN; [`Threshold::Inexact`] when the threshold
/// would have to go under `exact_above` (see [`select_candidates`]).
///
/// Why a threshold set is enough, and when. The ranking is by
/// probability, so `{i : p_i >= t}` is a prefix of it for any `t` (ties
/// at `t` included, tie order by id in both). Top-p keeps the shortest
/// prefix whose running f32 sum exceeds `top_p`. If the running sum over
/// the survivors exceeds it, that prefix lies inside the survivors and
/// the cut lands on the same entry with the same sum, because the
/// survivors are those very entries in that order. So the test is the
/// survivors' own mass exceeding `top_p`, checked with the f32 running
/// sum [`apply_top_p`] computes, not estimated. Min-p keeps
/// `p >= min_p * p_max` and nothing under that floor can be kept, so a
/// threshold at the floor is enough by itself: top-p on the floor's
/// survivors cuts where it would have, or not at all, and min-p would
/// have cut the rest.
///
/// The margin, and why the loop ends. A fixed window under the top
/// (keep `ln p_i >= ln p_max - ln(1/top_p) - margin` for a constant
/// margin) is not enough: with `p_max = 0.5` and 1,000 tokens at 0.0005,
/// top-p 0.9 needs 801 tokens 6.9 nats under the top, and a flatter tail
/// pushes the cut lower still. What is always enough is a bound on the
/// mass left out: every token under `t` has `p < t`, so less than `V * t`
/// is left out of a vocabulary of `V`, and with `t <= (1 - top_p) / V`
/// the survivors hold more than `top_p`. In logits (after temperature)
/// that keeps `x_i >= x_max - (ln V - ln(1 - top_p) + ln p_max)`: a margin
/// of `ln V - ln(1 - top_p)`, about 14 nats for Llama's 128K vocabulary at
/// top-p 0.9, narrowed by `ln p_max` when the top is confident. Real
/// distributions put the nucleus far closer to the top than that, so the
/// pass starts at `p_max / 256` and lowers the threshold 64-fold per
/// retry, never under the bound; a retry costs a compare pass over the
/// vocabulary, not a sort. If the f32 sum still falls short at the bound
/// (rounding, with the mass within a few ulps of `top_p`), the full sort
/// runs.
pub(crate) fn threshold_candidates(
    probs: &[f32],
    p_max: f32,
    top_p: f32,
    min_p: f32,
    exact_above: f32,
) -> Threshold {
    let top_p_on = top_p < 1.0 && top_p > 0.0;
    // NaN probabilities: sort them as before.
    if p_max.is_nan() || p_max <= 0.0 {
        return Threshold::TooMany;
    }
    // `apply_min_p`'s threshold, computed as it computes it.
    let floor = if min_p > 0.0 { min_p * p_max } else { 0.0 };
    // The mass bound: everything under it together holds < 1 - top_p.
    let bound = if top_p_on {
        ((1.0 - top_p as f64) / probs.len() as f64) as f32
    } else {
        0.0
    };
    let mut t = (p_max * FIRST_THRESHOLD).max(bound);
    let mut candidates: Vec<(u32, f32)> = Vec::with_capacity(256);
    loop {
        // Min-p's floor bounds the set: nothing under it is kept.
        let floored = !top_p_on || t <= floor;
        let thr = if floored { floor } else { t };
        // Entries under `exact_above` may read 0: a set reaching under it
        // could miss one.
        if thr.is_nan() || thr < exact_above {
            return Threshold::Inexact;
        }
        candidates.clear();
        if !collect_at_least(probs, thr, &mut candidates) {
            return Threshold::TooMany;
        }
        if floored {
            candidates.sort_unstable_by(rank_order);
            return Threshold::Kept(candidates);
        }
        // Clearly short of `top_p` (an f64 sum well under it): lower the
        // threshold without sorting.
        let mass: f64 = candidates.iter().map(|&(_, p)| p as f64).sum();
        if mass > top_p as f64 * (1.0 - 1e-3) {
            candidates.sort_unstable_by(rank_order);
            if top_p_cut(&candidates, top_p).is_some() {
                return Threshold::Kept(candidates);
            }
        }
        if t <= bound {
            return Threshold::TooMany;
        }
        t = (t * THRESHOLD_STEP).max(bound);
    }
}

/// Push `(i, p_i)` for every `p_i >= thr` onto `out`, in index order;
/// false (stopping) once that would pass [`MAX_SURVIVORS`]. A block of
/// [`BLOCK`] whose maximum is under `thr` is passed over whole, which is
/// what nearly every block is: the scan is a vectorised max, not a branch
/// per entry.
fn collect_at_least(probs: &[f32], thr: f32, out: &mut Vec<(u32, f32)>) -> bool {
    let mut chunks = probs.chunks_exact(BLOCK);
    let mut base = 0usize;
    for c in &mut chunks {
        if block_max(c) >= thr {
            for (k, &p) in c.iter().enumerate() {
                if p >= thr {
                    if out.len() == MAX_SURVIVORS {
                        return false;
                    }
                    out.push(((base + k) as u32, p));
                }
            }
        }
        base += BLOCK;
    }
    for (k, &p) in chunks.remainder().iter().enumerate() {
        if p >= thr {
            if out.len() == MAX_SURVIVORS {
                return false;
            }
            out.push(((base + k) as u32, p));
        }
    }
    true
}

/// What [`threshold_candidates`] found.
pub(crate) enum Threshold {
    /// The prefix of the ranking top-p and min-p cut from.
    Kept(Vec<(u32, f32)>),
    /// The threshold would go under the probabilities known exactly.
    Inexact,
    /// Too many survivors, or NaN probabilities: sort the vocabulary.
    TooMany,
}

/// Unit roundoff of f32 (half an ulp of 1.0).
const F32_U: f64 = 1.0 / (1u64 << 24) as f64;

/// The constrained draw without asking `accept` about every candidate.
///
/// Filtering first and then drawing (keep the accepted candidates, scale
/// them by the reciprocal of their f32 sum, draw `r`, take the first whose
/// running f32 sum exceeds `r`) needs that sum, and so an answer from
/// `accept` for every candidate. But the answer is usually settled long
/// before: walking the candidates in order, the accepted mass `A` so far
/// and the mass `R` of those not yet asked about bound the sum to
/// `[A, A + R]`, so an accepted candidate whose running share exceeds `r`
/// even against `A + R` is certainly the one drawn, and one whose share
/// is below `r` even against `A` certainly is not. Both tests carry a
/// margin for the f32 rounding the filtering draw does (the sum, the
/// reciprocal, the scaled terms and the running total), bounded per term
/// as the smaller of the term itself and an ulp of the sum it joins. When
/// a candidate's fate is within that margin the walk goes on; when the
/// candidates run out first, the filtering arithmetic runs on the full
/// accepted list, exactly as before. Either way the token is the one the
/// filtering draw gives with the same `rng`, which is drawn from once, on
/// the first accepted candidate, as there.
///
/// `None` when no candidate is accepted (no draw is made).
pub(crate) fn lazy_draw(
    rng: &mut Rng,
    candidates: &[(u32, f32)],
    accept: &mut impl FnMut(u32) -> bool,
) -> Option<u32> {
    let total: f64 = candidates.iter().map(|&(_, p)| p as f64).sum();
    let mut rest = total;
    let mut kept: Vec<(u32, f32)> = Vec::new();
    // Running sums of the kept probabilities, in f64.
    let mut prefix: Vec<f64> = Vec::new();
    let mut kept_mass = 0.0f64;
    // Rounding the filtering f32 sum may have incurred over the kept terms.
    let mut err_kept = 0.0f64;
    let mut r: Option<f32> = None;
    // The first kept candidate not yet ruled out.
    let mut next = 0usize;
    for (i, &(id, p)) in candidates.iter().enumerate() {
        rest = (rest - p as f64).max(0.0);
        if !accept(id) {
            if r.is_none() {
                continue;
            }
        } else {
            if !kept.is_empty() {
                err_kept += (p as f64).min(F32_U * (kept_mass + rest + p as f64));
            }
            kept_mass += p as f64;
            kept.push((id, p));
            prefix.push(kept_mass);
            if r.is_none() {
                r = Some(rng.next_unit_f32());
            }
        }
        let Some(r) = r else { continue };
        let r = r as f64;
        let n_rest = (candidates.len() - i - 1) as f64;
        let hi = kept_mass + rest;
        let err_sum = err_kept + rest.min(n_rest * F32_U * hi) + 2.0 * F32_U * hi;
        let sum_lo = kept_mass - err_sum;
        let sum_hi = hi + err_sum;
        while next < kept.len() {
            // The reciprocal, the scaled terms and the running total each
            // round by at most one unit per term; twice that, for slack.
            let slack = 4.0 * F32_U * (next as f64 + 4.0);
            let share = prefix[next];
            if sum_lo > 0.0 && share / sum_lo * (1.0 + slack) < r {
                next += 1; // certainly not drawn
            } else if share / sum_hi * (1.0 - slack) > r {
                return Some(kept[next].0); // certainly drawn
            } else {
                break; // not settled: ask about more candidates
            }
        }
    }
    if kept.is_empty() {
        return None;
    }
    // Every candidate asked about and the draw still unsettled: do it the
    // filtering way, with the `r` already drawn.
    renormalize(&mut kept);
    Some(categorical_at(
        r.expect("drawn with the first kept candidate"),
        &kept,
    ))
}

// ---------- pipeline transforms ----------

/// llama.cpp's repetition penalty, which is what Ollama's `repeat_penalty`
/// means: every *distinct* token in the window is penalised once, however
/// often it occurs there (a positive logit divided by `penalty`, any other
/// multiplied). Counting occurrences instead compounds it: in Llama 3.1's
/// JSON extraction replies the 64-token window holds ` "` 13 times (the
/// median over 100 of Ollama's), and 1.1^13 divides its logit by 3.5, so
/// the model drifts to `"type "`,
/// `"_summary"`, a placeholder copied from the prompt, or a value that is
/// not a string. Occurrence counts are llama.cpp's separate frequency
/// penalty, which Ollama defaults to off.
pub(crate) fn apply_repetition_penalty(logits: &mut [f32], history: &VecDeque<u32>, penalty: f32) {
    let mut ids: Vec<u32> = history.iter().copied().collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        let i = id as usize;
        if i >= logits.len() {
            continue;
        }
        if logits[i] > 0.0 {
            logits[i] /= penalty;
        } else {
            logits[i] *= penalty;
        }
    }
}

pub(crate) fn apply_temperature(logits: &mut [f32], temperature: f32) {
    let inv = 1.0 / temperature;
    for v in logits.iter_mut() {
        *v *= inv;
    }
}

/// Lanes of the softmax's max pass: independent maxima the compiler keeps
/// in vector registers.
const LANES: usize = 8;

/// Softmax in place; returns the largest probability. The max pass runs
/// in [`LANES`] lanes (the maximum of a set is the same value whichever
/// way it is found, so nothing downstream changes); the `exp` and the sum
/// stay one serial pass over the C library's `expf`, so the probabilities
/// are the ones the sampler always computed, bit for bit. The largest is
/// the maximum's `e^0 * (1 / sum)`, exactly `1 / sum`, and NaN when any
/// logit was NaN (which makes every probability NaN).
pub(crate) fn softmax_inplace(x: &mut [f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    let max = lane_max(x);
    let sum = exp_sum(x, max, 0.0);
    let inv = sum.recip();
    for v in x.iter_mut() {
        *v *= inv;
    }
    inv
}

/// `x[i] = e^(x[i] - max)`, added to `sum` one by one in order (the
/// serial f32 sum both softmaxes share); returns the sum.
#[inline(never)]
fn exp_sum(x: &mut [f32], max: f32, mut sum: f32) -> f32 {
    for v in x.iter_mut() {
        *v = (*v - max).exp();
        sum += *v;
    }
    sum
}

/// Every probability [`softmax_skipping`] leaves at 0 is under this; the
/// rest are [`softmax_inplace`]'s bit for bit.
pub(crate) const SKIPPED_BELOW: f32 = 6.0e-8;

/// [`softmax_inplace`] without the exponentials that cannot change the
/// sum: the same sum, the same largest probability, the same value for
/// every probability of [`SKIPPED_BELOW`] or more, and 0 for the ones it
/// leaves out, which are all under it. Returns the largest.
///
/// Why it is exact. The sum is one serial f32 sum in vocabulary order,
/// and adding a term under half an ulp of the running sum `S` rounds back
/// to `S` (round to nearest; it cannot reach the next value or the next
/// binade). With `S` in `[2^E, 2^(E+1))` half an ulp is `2^(E-24)`, so a
/// term `e^y` with `y < (E - 24) ln 2 - 0.001` is skipped: `e^y` is then
/// under `2^(E-24) * 0.999`, and `expf`'s rounding (under an ulp,
/// `1 + 2^-23`) cannot lift it to the half ulp. The test needs only `y`,
/// already computed, and `E`, which changes when the sum crosses a power
/// of two. Only a sum of 0 or a subnormal one skips nothing (NaN skips
/// nothing either and poisons the sum as before). The maximum's `y = 0`
/// is never skipped (the sum stays under `2^24`), so the largest is still
/// exactly `1 / sum`. A skipped term is under half an ulp of a running sum
/// no larger than the final one, so its probability is under `2^-24`
/// (times rounding), under [`SKIPPED_BELOW`].
///
/// At Llama's 128K vocabulary, after temperature, all but a few thousand
/// logits sit more than 17 nats under the maximum, so most `expf` calls go.
pub(crate) fn softmax_skipping(x: &mut [f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    let max = lane_max(x);
    let mut sum = 0.0f32;
    let mut skip_below = f32::NEG_INFINITY;
    // One entry: skip it or add its exponential, exactly as the serial
    // sum adds it.
    let one = |v: &mut f32, sum: &mut f32, skip_below: &mut f32| {
        let y = *v - max;
        if y < *skip_below {
            *v = 0.0;
            return;
        }
        let e = y.exp();
        *v = e;
        let next = *sum + e;
        if next.to_bits() != sum.to_bits() {
            let old_binade = sum.to_bits() >> 23;
            *sum = next;
            let binade = sum.to_bits() >> 23;
            if binade != old_binade {
                *skip_below = skip_limit(binade);
            }
        }
    };
    // A block whose largest logit is under the limit is zeroed whole (a
    // vectorised max and a store), which at a language model's vocabulary
    // is most blocks; the others go entry by entry. The block max ignores
    // NaN, so a NaN logit takes the plain softmax (every probability NaN,
    // as before).
    if x.iter().fold(false, |n, v| n | v.is_nan()) {
        return softmax_inplace(x);
    }
    //
    // A flat distribution leaves few blocks out and pays the per-entry
    // test for nothing: if three quarters of the first `PLAIN_AFTER`
    // blocks were mixed, the rest is the plain serial loop. Not sooner: a
    // vocabulary's first ids are its common tokens, high logits met while
    // the sum is still small, so the early blocks are mixed even when the
    // rest leaves out nearly everything. Exact either way, since a skip
    // only ever leaves out an addition that would not change the sum.
    const PLAIN_AFTER: usize = 512;
    let flat = |blocks: usize, mixed: usize| blocks == PLAIN_AFTER && mixed * 4 > blocks * 3;
    let mut blocks = 0usize;
    let mut mixed = 0usize;
    let mut done = 0usize;
    for c in x.chunks_exact_mut(BLOCK) {
        if flat(blocks, mixed) {
            break;
        }
        blocks += 1;
        done += BLOCK;
        if block_max(c) - max < skip_below {
            c.fill(0.0);
        } else {
            mixed += 1;
            for v in c.iter_mut() {
                one(v, &mut sum, &mut skip_below);
            }
        }
    }
    if flat(blocks, mixed) {
        sum = exp_sum(&mut x[done..], max, sum);
    } else {
        for v in x[done..].iter_mut() {
            one(v, &mut sum, &mut skip_below);
        }
    }
    let inv = sum.recip();
    for v in x.iter_mut() {
        *v *= inv;
    }
    inv
}

/// The `y` under which `e^y` is certainly under half an ulp of a sum whose
/// sign-and-exponent bits are `bits` (see [`softmax_skipping`]); minus
/// infinity for 0, subnormals, infinities, NaN and negative sums.
fn skip_limit(bits: u32) -> f32 {
    if bits == 0 || bits >= 255 {
        return f32::NEG_INFINITY;
    }
    let e = bits as f64 - 127.0;
    ((e - 24.0) * std::f64::consts::LN_2 - 1e-3) as f32
}

/// Entries per block of the skip and threshold scans.
const BLOCK: usize = 64;

/// The maximum of a block of [`BLOCK`] entries, in [`LANES`] independent
/// lanes so it vectorises (NaN ignored).
#[inline(always)]
fn block_max(c: &[f32]) -> f32 {
    let mut lanes = [f32::NEG_INFINITY; LANES];
    for j in 0..BLOCK / LANES {
        for k in 0..LANES {
            lanes[k] = lanes[k].max(c[j * LANES + k]);
        }
    }
    lanes.iter().fold(f32::NEG_INFINITY, |m, &v| m.max(v))
}

/// The maximum, in [`LANES`] lanes. The same value a serial scan finds
/// when no entry is NaN (a NaN makes every probability NaN either way).
fn lane_max(x: &[f32]) -> f32 {
    let mut lanes = [f32::NEG_INFINITY; LANES];
    let mut chunks = x.chunks_exact(LANES);
    for c in &mut chunks {
        for k in 0..LANES {
            lanes[k] = lanes[k].max(c[k]);
        }
    }
    chunks
        .remainder()
        .iter()
        .chain(lanes.iter())
        .fold(f32::NEG_INFINITY, |m, &v| m.max(v))
}

pub(crate) fn apply_top_p(candidates: &mut Vec<(u32, f32)>, top_p: f32) {
    // Candidates are sorted by prob desc. Truncate at the first index whose
    // *prefix* sum strictly exceeds `top_p`. Always keep the first.
    let cutoff = top_p_cut(candidates, top_p).unwrap_or(candidates.len());
    candidates.truncate(cutoff.max(1));
}

/// The length of the shortest prefix whose running f32 sum exceeds
/// `top_p`; `None` when the whole list's does not.
pub(crate) fn top_p_cut(candidates: &[(u32, f32)], top_p: f32) -> Option<usize> {
    let mut cum = 0.0f32;
    for (i, &(_, p)) in candidates.iter().enumerate() {
        cum += p;
        if cum > top_p {
            return Some(i + 1);
        }
    }
    None
}

pub(crate) fn apply_min_p(candidates: &mut Vec<(u32, f32)>, min_p: f32) {
    let Some(&(_, top)) = candidates.first() else {
        return;
    };
    let threshold = min_p * top;
    candidates.retain(|&(_, p)| p >= threshold);
}

pub(crate) fn renormalize(candidates: &mut [(u32, f32)]) {
    let sum: f32 = candidates.iter().map(|&(_, p)| p).sum();
    if sum > 0.0 {
        let inv = sum.recip();
        for (_, p) in candidates.iter_mut() {
            *p *= inv;
        }
    }
}

pub(crate) fn sample_categorical(rng: &mut Rng, candidates: &[(u32, f32)]) -> u32 {
    debug_assert!(!candidates.is_empty(), "no candidates to sample from");
    categorical_at(rng.next_unit_f32(), candidates)
}

/// The categorical draw for a given uniform `r`: the first candidate
/// whose running probability exceeds `r`.
pub(crate) fn categorical_at(r: f32, candidates: &[(u32, f32)]) -> u32 {
    let mut cum = 0.0f32;
    for &(id, p) in candidates {
        cum += p;
        if r < cum {
            return id;
        }
    }
    // Fallback for floating-point sum rounding errors.
    candidates.last().map(|&(id, _)| id).unwrap_or(0)
}

/// The ranking order: probability descending, the lower id first on a
/// tie, so every route to the ranking ([`ranked`] over the vocabulary or
/// its top `k`, [`threshold_candidates`] over a prefix) puts the same
/// entries in the same order.
pub(crate) fn rank_order(a: &(u32, f32), b: &(u32, f32)) -> Ordering {
    b.1.partial_cmp(&a.1)
        .unwrap_or(Ordering::Equal)
        .then(a.0.cmp(&b.0))
}

/// `(id, prob)` pairs in descending probability ([`rank_order`]). With
/// `top_k > 0` only the `k` most probable survive.
pub(crate) fn ranked(probs: &[f32], top_k: usize) -> Vec<(u32, f32)> {
    let mut candidates: Vec<(u32, f32)> = probs
        .iter()
        .enumerate()
        .map(|(i, &p)| (i as u32, p))
        .collect();
    if top_k > 0 && top_k < candidates.len() {
        candidates.select_nth_unstable_by(top_k - 1, rank_order);
        candidates.truncate(top_k);
    }
    candidates.sort_unstable_by(rank_order);
    candidates
}

/// Rescans [`argmax_where`] makes before ranking the vocabulary instead.
const ARGMAX_RESCANS: usize = 4;

/// How many of the best ids the ranking after [`ARGMAX_RESCANS`] sorts
/// first; the rest are sorted only if none of these is accepted.
const ARGMAX_HEAD: usize = 256;

/// Argmax over the ids `accept` allows; falls back to the unconstrained
/// argmax if every id is rejected. The answer is [`argmax_where_scan`]'s
/// (ids in order of logit, highest first, the lower id first on a tie):
/// the first few rejections strike the id out and rescan, as that does,
/// but a constraint that keeps rejecting (a schema steering the model
/// off the key it wanted) would cost a pass over the vocabulary per
/// rejection, so after [`ARGMAX_RESCANS`] the remaining ids are ranked
/// once, the best [`ARGMAX_HEAD`] by a selection pass, and walked.
pub(crate) fn argmax_where(logits: &mut [f32], accept: &mut impl FnMut(u32) -> bool) -> u32 {
    let first = argmax(logits);
    let mut best = first;
    for _ in 0..ARGMAX_RESCANS {
        if accept(best) {
            return best;
        }
        logits[best as usize] = f32::NEG_INFINITY;
        best = argmax(logits);
        if logits[best as usize] == f32::NEG_INFINITY {
            return first;
        }
    }
    // Every id the scan could still return: above -inf (NaN never is).
    let mut rest: Vec<(u32, f32)> = logits
        .iter()
        .enumerate()
        .filter(|&(_, &v)| v > f32::NEG_INFINITY)
        .map(|(i, &v)| (i as u32, v))
        .collect();
    let order = |a: &(u32, f32), b: &(u32, f32)| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(Ordering::Equal)
            .then(a.0.cmp(&b.0))
    };
    let head = ARGMAX_HEAD.min(rest.len());
    if head < rest.len() {
        rest.select_nth_unstable_by(head - 1, order);
    }
    rest[..head].sort_unstable_by(order);
    if let Some(&(id, _)) = rest[..head].iter().find(|&&(id, _)| accept(id)) {
        return id;
    }
    let tail = &mut rest[head..];
    tail.sort_unstable_by(order);
    tail.iter()
        .find(|&&(id, _)| accept(id))
        .map_or(first, |&(id, _)| id)
}

/// Argmax over the ids `accept` allows: rejected ids are struck out and
/// the scan repeats, one pass per rejection. Falls back to the
/// unconstrained argmax if every id is rejected. The reference
/// [`argmax_where`] is tested against.
pub(crate) fn argmax_where_scan(logits: &mut [f32], accept: &mut impl FnMut(u32) -> bool) -> u32 {
    let first = argmax(logits);
    let mut best = first;
    loop {
        if accept(best) {
            return best;
        }
        logits[best as usize] = f32::NEG_INFINITY;
        best = argmax(logits);
        if logits[best as usize] == f32::NEG_INFINITY {
            return first;
        }
    }
}

pub(crate) fn argmax(logits: &[f32]) -> u32 {
    let mut best_i = 0u32;
    let mut best = f32::NEG_INFINITY;
    for (i, &v) in logits.iter().enumerate() {
        if v > best {
            best = v;
            best_i = i as u32;
        }
    }
    best_i
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Logits shaped like a language model's over a vocabulary of `vocab`:
    /// six peaks, a body of 400 plausible tokens, and a long tail well
    /// under them (sums of uniforms, so roughly normal). At temperature
    /// 0.7 top-p 0.9 keeps a few dozen tokens, at 1.0 a few hundred; top-p
    /// 0.95 at 1.0 reaches into the tail far enough to need the full sort.
    fn lm_logits(vocab: usize, seed: u64) -> Vec<f32> {
        let mut rng = Rng::from_seed(seed);
        let normal = |rng: &mut Rng| (0..4).map(|_| rng.next_unit_f32()).sum::<f32>() - 2.0;
        let pick = |rng: &mut Rng| (rng.next_u64() % vocab as u64) as usize;
        let mut v: Vec<f32> = (0..vocab).map(|_| 2.0 * normal(&mut rng) - 3.0).collect();
        for _ in 0..400.min(vocab) {
            let i = pick(&mut rng);
            v[i] = 4.5 + 1.5 * normal(&mut rng);
        }
        for peak in [10.0, 9.5, 9.2, 8.8, 8.5, 8.0] {
            let i = pick(&mut rng);
            v[i] = peak;
        }
        v
    }

    /// The fixed-window counterexample: `p_max = 0.5` and 1,000 tokens at
    /// 0.0005, so top-p 0.9 keeps 801 tokens 6.9 nats under the top.
    fn wide_nucleus(vocab: usize) -> Vec<f32> {
        let mut v = vec![-30.0f32; vocab];
        v[5] = 0.5f32.ln();
        for x in v.iter_mut().skip(100).take(1000) {
            *x = 0.0005f32.ln();
        }
        v
    }

    fn params(temperature: f32, top_k: u32, top_p: f32, min_p: f32) -> SamplerParams {
        SamplerParams {
            temperature,
            top_k,
            top_p,
            min_p,
            repetition_penalty: 1.0,
            repetition_window: 0,
            seed: 0,
            probe: None,
        }
    }

    /// Steps 3–4 for one call with no history.
    fn probs(logits: &[f32], temperature: f32) -> Vec<f32> {
        let mut work = logits.to_vec();
        apply_temperature(&mut work, temperature);
        softmax_inplace(&mut work);
        work
    }

    /// The pipeline before the threshold pass: every truncation over the
    /// full ranking (a sort of the whole vocabulary at `top_k = 0`).
    fn candidates_full_sort(logits: &[f32], p: &SamplerParams) -> Vec<(u32, f32)> {
        select_candidates_full(&probs(logits, p.temperature), p)
    }

    /// Steps 3–8 as [`Sampler::sample_where`] runs them: the skipping
    /// softmax, and the exact one when the route asks for it.
    fn candidates_now(logits: &[f32], p: &SamplerParams) -> Vec<(u32, f32)> {
        let mut work = logits.to_vec();
        apply_temperature(&mut work, p.temperature);
        let p_max = softmax_skipping(&mut work);
        select_candidates(&work, p_max, SKIPPED_BELOW, p).unwrap_or_else(|| {
            let probs = probs(logits, p.temperature);
            select_candidates(&probs, pmax(&probs), 0.0, p).expect("exact")
        })
    }

    /// The largest probability, by a scan.
    fn pmax(probs: &[f32]) -> f32 {
        probs.iter().fold(0.0f32, |m, &p| m.max(p))
    }

    /// Steps 3–4 with the threshold pass alone: `None` when it gives up.
    fn threshold(logits: &[f32], p: &SamplerParams) -> Option<Vec<(u32, f32)>> {
        let mut work = logits.to_vec();
        apply_temperature(&mut work, p.temperature);
        let p_max = softmax_skipping(&mut work);
        match threshold_candidates(&work, p_max, p.top_p, p.min_p, SKIPPED_BELOW) {
            Threshold::Kept(c) => Some(c),
            _ => None,
        }
    }

    /// End to end: the sampler draws the token the full-sort, all-`expf`
    /// pipeline draws ([`Sampler::sample_where_filtering`]), same seed,
    /// over 16 steps of each configuration with the repetition penalty
    /// on, and under a constraint that accepts only tail tokens (nothing
    /// the truncation keeps, so the exact whole ranking is walked).
    #[test]
    fn the_sampler_draws_what_the_full_sort_draws() {
        let configs = [
            params(0.7, 0, 0.9, 0.0),
            params(1.0, 0, 0.95, 0.0),
            params(1.0, 0, 0.999, 0.0),
            params(0.8, 0, 1.0, 0.05),
            params(0.7, 0, 0.9, 1e-9),
            params(0.7, 40, 0.9, 0.0),
            params(1.0, 20_000, 1.0, 0.0),
            params(1.2, 0, 1.0, 0.0),
        ];
        for (c, p) in configs.iter().enumerate() {
            let mut p = p.clone();
            p.repetition_penalty = 1.1;
            p.repetition_window = 16;
            p.seed = 7 + c as u64;
            let mut a = Sampler::new(p.clone());
            let mut b = Sampler::new(p.clone());
            for step in 0..16u64 {
                let logits = lm_logits(32_000, 100 * c as u64 + step);
                let x = a.sample(&logits);
                let y = b.sample_where_filtering(&logits, |_| true);
                assert_eq!(x, y, "{p:?}, step {step}");
                a.record(x);
                b.record(y);
                let tail = |id: u32| id % 7 == 3 && logits[id as usize] < -4.0;
                let x = a.sample_where(&logits, tail);
                let y = b.sample_where_filtering(&logits, tail);
                assert_eq!(x, y, "{p:?}, step {step}, constrained");
            }
        }
    }

    /// The skipping softmax against the exact one on the kernel lengths
    /// and four shapes: the largest probability bit for bit, every entry
    /// it computes bit for bit, every entry it leaves at 0 exactly under
    /// `SKIPPED_BELOW`; and at Llama's vocabulary it leaves most out.
    #[test]
    fn the_skipping_softmax_is_exact_where_it_computes() {
        for &n in &[1usize, 3, 4, 5, 15, 16, 17, 31, 32, 33, 2049, 8195, 128_256] {
            for shape in 0..4 {
                let mut x = lm_logits(n, 9 + n as u64);
                match shape {
                    1 => x.iter_mut().for_each(|v| *v = (*v * 3.0).round()),
                    2 => x.iter_mut().step_by(2).for_each(|v| *v = f32::NEG_INFINITY),
                    3 => x.iter_mut().for_each(|v| *v /= 0.3),
                    _ => {}
                }
                let mut want = x.clone();
                let p_want = softmax_inplace(&mut want);
                let mut got = x.clone();
                let p_got = softmax_skipping(&mut got);
                assert_eq!(p_got.to_bits(), p_want.to_bits(), "n = {n}, shape {shape}");
                let mut skipped = 0;
                for (i, (&g, &w)) in got.iter().zip(&want).enumerate() {
                    if g == 0.0 && w != 0.0 {
                        assert!(w < SKIPPED_BELOW, "n = {n}, shape {shape}, i = {i}: {w}");
                        skipped += 1;
                    } else {
                        assert_eq!(g.to_bits(), w.to_bits(), "n = {n}, shape {shape}, i = {i}");
                    }
                }
                if n == 128_256 && shape == 3 {
                    assert!(skipped > n / 2, "only {skipped} of {n} left out");
                }
            }
        }
    }

    /// The softmax as it was before the lane max: one serial max scan.
    fn softmax_serial(x: &mut [f32]) {
        let mut max = x[0];
        for &v in x.iter() {
            if v > max {
                max = v;
            }
        }
        let mut sum = 0.0f32;
        for v in x.iter_mut() {
            *v = (*v - max).exp();
            sum += *v;
        }
        let inv = sum.recip();
        for v in x.iter_mut() {
            *v *= inv;
        }
    }

    /// The softmax's probabilities are the serial one's bit for bit on the
    /// kernel lengths (ties for the maximum and masked logits included),
    /// and the largest it returns is the largest of them.
    #[test]
    fn softmax_is_the_serial_softmax_bit_for_bit() {
        for &n in &[1usize, 3, 4, 5, 15, 16, 17, 31, 32, 33, 2049, 8195, 128_256] {
            for shape in 0..3 {
                let mut x = lm_logits(n, 5 + n as u64);
                if shape == 1 {
                    x.iter_mut().for_each(|v| *v = v.round());
                }
                if shape == 2 {
                    x.iter_mut().step_by(2).for_each(|v| *v = f32::NEG_INFINITY);
                    x[n - 1] = 0.5;
                }
                let mut want = x.clone();
                softmax_serial(&mut want);
                let mut got = x.clone();
                let p_max = softmax_inplace(&mut got);
                let b = |v: &[f32]| v.iter().map(|p| p.to_bits()).collect::<Vec<_>>();
                assert_eq!(b(&got), b(&want), "n = {n}, shape {shape}");
                assert_eq!(p_max.to_bits(), pmax(&want).to_bits(), "n = {n}");
            }
        }
    }

    fn bits(c: &[(u32, f32)]) -> Vec<(u32, u32)> {
        c.iter().map(|&(id, p)| (id, p.to_bits())).collect()
    }

    /// Every route to the candidates returns the full sort's list, entry
    /// for entry and bit for bit, over shapes that exercise the threshold
    /// pass, its retries, the min-p floor, ties, masked logits and the
    /// fallback to the full sort.
    #[test]
    fn the_threshold_pass_keeps_what_the_full_sort_keeps() {
        let configs = [
            params(0.7, 0, 0.9, 0.0),
            params(1.0, 0, 0.95, 0.0),
            params(1.5, 0, 0.99, 0.0),
            params(1.0, 0, 0.999, 0.0),
            params(0.8, 0, 1.0, 0.05),
            params(0.7, 0, 0.9, 0.05),
            params(1.0, 0, 0.95, 0.001),
            params(2.0, 0, 0.5, 0.0),
            params(5.0, 0, 0.9, 0.0),
            params(0.7, 40, 0.9, 0.0),
            params(0.7, 200_000, 0.9, 0.0),
            params(1.0, 0, 1.0, 0.0),
        ];
        let lengths = [
            1usize, 3, 4, 5, 15, 16, 17, 31, 32, 33, 2049, 8195, 32_000, 128_256,
        ];
        let mut threshold_hits = 0;
        for &n in &lengths {
            let mut shapes: Vec<(&str, Vec<f32>)> = vec![
                ("lm", lm_logits(n, n as u64)),
                ("flat", vec![0.25; n]),
                // Coarse logits: ties everywhere, broken by id in both.
                (
                    "quantized",
                    lm_logits(n, 7 + n as u64)
                        .iter()
                        .map(|x| (x * 2.0).round() / 2.0)
                        .collect(),
                ),
                (
                    "masked",
                    lm_logits(n, 11 + n as u64)
                        .iter()
                        .enumerate()
                        .map(|(i, &x)| if i % 2 == 1 { f32::NEG_INFINITY } else { x })
                        .collect(),
                ),
            ];
            if n >= 2049 {
                shapes.push(("wide nucleus", wide_nucleus(n)));
            }
            for (shape, logits) in &shapes {
                for p in &configs {
                    let want = candidates_full_sort(logits, p);
                    let got = candidates_now(logits, p);
                    assert_eq!(
                        bits(&got),
                        bits(&want),
                        "{shape}, n = {n}, {p:?}: {} kept vs {}",
                        got.len(),
                        want.len()
                    );
                    if p.top_k == 0 && threshold(logits, p).is_some() {
                        threshold_hits += 1;
                    }
                }
            }
        }
        // The pass is taken, not only the fallback.
        assert!(
            threshold_hits > 200,
            "threshold pass taken {threshold_hits} times"
        );
    }

    /// The language-model shape at Llama's vocabulary goes through the
    /// threshold pass (no full sort) at the settings the box uses, and the
    /// counterexample to a fixed window keeps its nucleus.
    #[test]
    fn realistic_logits_take_the_threshold_pass() {
        let logits = lm_logits(128_256, 1);
        for (t, top_p) in [(0.3, 0.9), (0.7, 0.9), (0.7, 0.95), (1.0, 0.9)] {
            let kept = threshold(&logits, &params(t, 0, top_p, 0.0))
                .unwrap_or_else(|| panic!("temperature {t}, top-p {top_p}: fell back"));
            assert!(kept.len() < MAX_SURVIVORS);
        }
        let v = wide_nucleus(128_256);
        let p = params(1.0, 0, 0.9, 0.0);
        let got = candidates_now(&v, &p);
        assert_eq!(bits(&got), bits(&candidates_full_sort(&v, &p)));
        // 0.5 + 800 * 0.0005 is 0.9 on paper; the f32 sum needs one more.
        assert!(got.len() > 800, "{} kept", got.len());
    }

    /// Greedy and `temperature = 0` take the argmax at Llama's vocabulary,
    /// and `top_k = 1` at a temperature equals it.
    #[test]
    fn greedy_and_top_k_one_take_the_argmax() {
        let logits = lm_logits(128_256, 3);
        let best = argmax(&logits);
        assert_eq!(Sampler::new(SamplerParams::greedy()).sample(&logits), best);
        assert_eq!(Sampler::new(params(0.0, 0, 0.9, 0.0)).sample(&logits), best);
        let mut s = Sampler::new(params(0.7, 1, 0.9, 0.0));
        for _ in 0..16 {
            assert_eq!(s.sample(&logits), best);
        }
    }

    /// The sampler's own draw ([`categorical_at`] over the renormalised
    /// list, which [`lazy_draw`] reproduces exactly when every id is
    /// accepted), found by binary search over the same f32 running sums so
    /// 100K draws stay cheap in a debug build.
    fn draws(cands: &[(u32, f32)], seed: u64, n: usize) -> Vec<u32> {
        let mut c = cands.to_vec();
        renormalize(&mut c);
        let mut cum = Vec::with_capacity(c.len());
        let mut acc = 0.0f32;
        for &(_, p) in &c {
            acc += p;
            cum.push(acc);
        }
        let mut rng = Rng::from_seed(seed);
        (0..n)
            .map(|_| {
                let r = rng.next_unit_f32();
                let i = cum.partition_point(|&s| s <= r).min(c.len() - 1);
                debug_assert_eq!(c[i].0, categorical_at(r, &c));
                c[i].0
            })
            .collect()
    }

    /// The chi-square critical value for `df` degrees of freedom `z`
    /// standard deviations into the upper tail (Wilson-Hilferty).
    fn chi2_critical(df: f64, z: f64) -> f64 {
        let a = 2.0 / (9.0 * df);
        df * (1.0 - a + z * a.sqrt()).powi(3)
    }

    /// The distribution is unchanged: 100K draws from the candidates the
    /// sampler keeps now and 100K from the full sort's, with independent
    /// seeds, over a 128,256-logit language-model shape at temperatures
    /// 0.3 / 0.7 / 1.0, top-p 0.9 and 0.95, top-k 0 and 40. Two-sample
    /// chi-square over every token drawn at least 10 times in all (the
    /// rest pooled into one bin): `X² = Σ (a - b)² / (a + b)` on
    /// `bins - 1` degrees of freedom, against the 0.1 % critical value
    /// (z = 3.09). The candidate list is a function of the logits alone
    /// here (no history, no constraint), so each implementation builds it
    /// once per configuration and the 100K draws are the sampler's draw
    /// over it. The statistics print with `--nocapture`.
    #[test]
    fn histograms_match_the_full_sort() {
        const N: usize = 100_000;
        let logits = lm_logits(128_256, 42);
        let mut worst = 0.0f64;
        for t in [0.3f32, 0.7, 1.0] {
            for top_p in [0.9f32, 0.95] {
                for top_k in [0u32, 40] {
                    let p = params(t, top_k, top_p, 0.0);
                    let kept = candidates_now(&logits, &p);
                    let route = if top_k > 0 {
                        "selection"
                    } else if threshold(&logits, &p).is_some() {
                        "threshold"
                    } else {
                        "full sort"
                    };
                    let new = draws(&kept, 1, N);
                    let old = draws(&candidates_full_sort(&logits, &p), 2, N);
                    let mut counts: std::collections::BTreeMap<u32, (u64, u64)> =
                        std::collections::BTreeMap::new();
                    for &id in &new {
                        counts.entry(id).or_default().0 += 1;
                    }
                    for &id in &old {
                        counts.entry(id).or_default().1 += 1;
                    }
                    let (mut x2, mut bins) = (0.0f64, 0usize);
                    let (mut pool_a, mut pool_b) = (0u64, 0u64);
                    for &(a, b) in counts.values() {
                        if a + b >= 10 {
                            x2 += (a as f64 - b as f64).powi(2) / (a + b) as f64;
                            bins += 1;
                        } else {
                            pool_a += a;
                            pool_b += b;
                        }
                    }
                    if pool_a + pool_b > 0 {
                        x2 += (pool_a as f64 - pool_b as f64).powi(2) / (pool_a + pool_b) as f64;
                        bins += 1;
                    }
                    let df = (bins.max(2) - 1) as f64;
                    let crit = chi2_critical(df, 3.09);
                    println!(
                        "T {t} top-p {top_p} top-k {top_k}: {} kept ({route}), {} drawn, X² {x2:.1} on {df} df (0.1% critical {crit:.1})",
                        kept.len(),
                        counts.len()
                    );
                    assert!(
                        x2 < crit,
                        "T {t} top-p {top_p} top-k {top_k}: X² {x2:.1} >= {crit:.1} on {df} df"
                    );
                    worst = worst.max(x2 / crit);
                }
            }
        }
        println!("worst X² / critical: {worst:.3}");
    }

    /// Per-call cost at Llama's vocabulary with the box's 8B settings
    /// (temperature 0.7, top-p 0.9, top-k 0, repeat penalty 1.1 over 64
    /// tokens): the sampler against the full-sort pipeline.
    /// `cargo test -p aalpaca-sample --release --lib -- --ignored --nocapture sampling_cost`
    #[test]
    #[ignore]
    fn sampling_cost_per_call() {
        let logits = lm_logits(128_256, 5);
        let mut p = params(0.7, 0, 0.9, 0.0);
        p.repetition_penalty = 1.1;
        p.repetition_window = 64;
        let mut s = Sampler::new(p.clone());
        let mut r = Sampler::new(p);
        for i in 0..64 {
            s.record(1000 + i);
            r.record(1000 + i);
        }
        for (name, full) in [("threshold", false), ("full sort", true)] {
            let n = 400;
            let t = std::time::Instant::now();
            let mut x = 0u64;
            for _ in 0..n {
                x += if full {
                    r.sample_where_filtering(&logits, |_| true)
                } else {
                    s.sample(&logits)
                } as u64;
            }
            let us = t.elapsed().as_secs_f64() * 1e6 / n as f64;
            println!("{name}: {us:.0} µs per call ({x})");
        }
        // Where the threshold call's time goes.
        let n = 400;
        let (mut prep, mut soft, mut sel) = (0.0, 0.0, 0.0);
        let mut x = 0usize;
        for _ in 0..n {
            let t = std::time::Instant::now();
            let mut work = logits.to_vec();
            apply_temperature(&mut work, 0.7);
            let t1 = std::time::Instant::now();
            let p_max = softmax_skipping(&mut work);
            let t2 = std::time::Instant::now();
            x += select_candidates(&work, p_max, SKIPPED_BELOW, s.params()).map_or(0, |c| c.len());
            let t3 = std::time::Instant::now();
            prep += (t1 - t).as_secs_f64();
            soft += (t2 - t1).as_secs_f64();
            sel += (t3 - t2).as_secs_f64();
        }
        let us = |s: f64| s * 1e6 / n as f64;
        println!(
            "copy + temperature {:.0} µs, softmax {:.0} µs, selection {:.0} µs ({x})",
            us(prep),
            us(soft),
            us(sel)
        );
        // The two softmaxes interleaved on the same temperature-scaled
        // input, so the box's load hits both alike.
        let scaled: Vec<f32> = logits.iter().map(|v| v / 0.7).collect();
        let mut w = scaled.clone();
        let (mut exact, mut skipping) = (0.0, 0.0);
        for _ in 0..n {
            w.copy_from_slice(&scaled);
            let t = std::time::Instant::now();
            softmax_inplace(&mut w);
            exact += t.elapsed().as_secs_f64();
            w.copy_from_slice(&scaled);
            let t = std::time::Instant::now();
            softmax_skipping(&mut w);
            skipping += t.elapsed().as_secs_f64();
        }
        let left_out = w.iter().filter(|&&p| p == 0.0).count();
        let p_max = pmax(&w);
        let t = std::time::Instant::now();
        let mut kept = 0;
        for _ in 0..n {
            if let Threshold::Kept(c) = threshold_candidates(&w, p_max, 0.9, 0.0, 0.0) {
                kept += c.len();
            }
        }
        println!(
            "threshold pass alone {:.0} µs ({} survivors)",
            us(t.elapsed().as_secs_f64()),
            kept / n
        );
        println!(
            "softmax exact {:.0} µs, skipping {:.0} µs ({left_out} of {} left out)",
            us(exact),
            us(skipping),
            w.len()
        );
        // As the scheduler sees it: fresh logits each call (eight vectors
        // in turn, 4 MB, past the L2), the thread idle for a decode step's
        // ~25 ms in between.
        let sets: Vec<Vec<f32>> = (0..8).map(|i| lm_logits(128_256, 50 + i)).collect();
        let mut g = Sampler::new(SamplerParams {
            repetition_penalty: 1.1,
            repetition_window: 64,
            ..SamplerParams::greedy()
        });
        for (name, greedy) in [("threshold", false), ("greedy", true)] {
            let n = 80;
            let mut total = 0.0;
            for i in 0..n {
                std::thread::sleep(std::time::Duration::from_millis(25));
                let t = std::time::Instant::now();
                x += if greedy {
                    g.sample(&sets[i % 8])
                } else {
                    s.sample(&sets[i % 8])
                } as usize;
                total += t.elapsed().as_secs_f64();
            }
            println!(
                "{name}, cold: {:.0} µs per call ({x})",
                total * 1e6 / n as f64
            );
        }
    }
}
