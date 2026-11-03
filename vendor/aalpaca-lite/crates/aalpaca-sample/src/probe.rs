//! A diagnostic tap on the logits a [`crate::Sampler`] picks from.
//!
//! `aalpaca conform --top-logits N` hands one to a generation (through
//! [`crate::SamplerParams::probe`]) and reads, for every token the model
//! sampled, the `N` highest logits of the row it was sampled from and the
//! row's log-sum-exp, so a divergence from a reference can be judged: a
//! near tie that numerical noise flips, or a clear margin that one side
//! gets wrong. The logits are the row as the forward pass produced it,
//! before any repetition penalty or temperature. Off (`None`) everywhere
//! else; a probe costs one pass over the row per token.

use std::sync::{Arc, Mutex};

/// One sampled row: its `n` highest logits, highest first (lower id first
/// on a tie), and `ln Σ exp(logit)` over the whole row, so
/// `logit - logsumexp` is the token's log-probability.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeRow {
    pub top: Vec<(u32, f32)>,
    pub logsumexp: f32,
}

/// See the module docs. Clones share the rows.
#[derive(Debug, Clone)]
pub struct LogitProbe {
    n: usize,
    rows: Arc<Mutex<Vec<ProbeRow>>>,
}

impl LogitProbe {
    /// A probe keeping the `n` highest logits of each row (at least one).
    pub fn new(n: usize) -> Self {
        Self {
            n: n.max(1),
            rows: Arc::default(),
        }
    }

    /// The rows recorded so far, one per sampled token, in order.
    pub fn rows(&self) -> Vec<ProbeRow> {
        self.rows.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub(crate) fn record(&self, logits: &[f32]) {
        let row = top_row(logits, self.n);
        self.rows
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(row);
    }
}

/// The `n` highest logits of `logits` and its log-sum-exp.
pub fn top_row(logits: &[f32], n: usize) -> ProbeRow {
    let mut top: Vec<(u32, f32)> = Vec::with_capacity(n + 1);
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut sum = 0.0f64;
    for (i, &x) in logits.iter().enumerate() {
        sum += ((x - max) as f64).exp();
        // Kept sorted, highest first; equal logits keep the lower id first.
        if top.len() < n || x > top[top.len() - 1].1 {
            let at = top.partition_point(|&(_, y)| y >= x);
            top.insert(at, (i as u32, x));
            top.truncate(n);
        }
    }
    ProbeRow {
        top,
        logsumexp: max + sum.ln() as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_row_keeps_the_highest_in_order_and_the_log_sum_exp() {
        let logits = [1.0, 5.0, 3.0, 5.0, -2.0, 4.0];
        let row = top_row(&logits, 3);
        assert_eq!(row.top, vec![(1, 5.0), (3, 5.0), (5, 4.0)]);
        let want = logits
            .iter()
            .map(|&x: &f32| (x as f64).exp())
            .sum::<f64>()
            .ln();
        assert!((row.logsumexp as f64 - want).abs() < 1e-5);
        assert_eq!(top_row(&logits, 10).top.len(), logits.len());
    }

    #[test]
    fn the_probe_records_each_sampled_row() {
        let probe = LogitProbe::new(2);
        let mut s = crate::Sampler::new(crate::SamplerParams {
            probe: Some(probe.clone()),
            ..crate::SamplerParams::greedy()
        });
        assert_eq!(s.sample(&[0.0, 2.0, 1.0]), 1);
        assert_eq!(s.sample_where(&[3.0, 2.0, 1.0], |id| id != 0), 1);
        let rows = probe.rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].top, vec![(1, 2.0), (2, 1.0)]);
        // The row as given, before the constraint excluded id 0.
        assert_eq!(rows[1].top, vec![(0, 3.0), (1, 2.0)]);
    }
}
