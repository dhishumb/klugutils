//! Step-dependency analysis for the coding-agent loop (Phase 12/6).
//!
//! Today the loop runs steps strictly in order. This module computes
//! which subsets *could* run in parallel, based on `target_files`
//! overlap (steps that touch the same file must be ordered; steps
//! with disjoint targets are independent).
//!
//! The output is a list of "groups". All steps in a group are
//! independent of one another; groups themselves are processed in
//! plan order. Today the chat pane uses this purely as a render
//! annotation ("step 3 / group 2 of 4") so the user can see where
//! work *could* be parallelised. Actual concurrent dispatch is
//! deferred: the agent layer keeps one session per agent, and
//! sending two prompts down the same channel doesn't get us real
//! parallelism with single-stream backends like ollama. Once
//! multi-stream agents (or a per-step session pool) land, the
//! dispatch loop can fan out across each group's steps directly.
//!
//! ## Algorithm
//!
//! Greedy, plan-order. Walk the steps; for each step, try to add it
//! to the current open group:
//!   - if its `target_files` overlap with anything already in the
//!     group, close the group and start a new one with this step;
//!   - otherwise add it.
//!
//! Steps with empty `target_files` are conservatively treated as
//! "touches everything" — they close the current group and start
//! their own. Same for `Investigate` / `Run` intents: they're
//! cheap (typically read-only) but their effects are opaque, so we
//! don't reorder around them.
//!
//! ## Why greedy and not full DAG topological sort?
//!
//! The planner emits steps in the order it wants them executed.
//! Even when two steps could theoretically swap, the planner's
//! ordering often encodes intent ("first refactor the trait, then
//! update each impl"). A greedy pass preserves the planner's
//! sequence while letting genuinely-independent neighbours group
//! together. A full DAG would surface more parallelism but at the
//! cost of running edits in an order the planner didn't intend.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::coder::decomposer::{CoderPlan, CoderStep, StepIntent};

/// One group of steps in a [`StepDag`]. Indices reference the
/// originating `CoderPlan::steps` array.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StepGroup {
    pub members: Vec<usize>,
}

/// Result of [`analyze`]. `groups[i]` is the `i`-th
/// parallelism-eligible batch (1-based for display purposes); within
/// a group every step is independent of every other step in the same
/// group.
#[derive(Clone, Debug, Default)]
pub struct StepDag {
    pub groups: Vec<StepGroup>,
}

impl StepDag {
    /// `group_of[i]` is the group index (0-based) that step `i`
    /// belongs to. Returns `None` if `i` is out of range.
    pub fn group_of(&self, step_index: usize) -> Option<usize> {
        self.groups
            .iter()
            .position(|g| g.members.contains(&step_index))
    }

    /// Count of groups with > 1 member. Useful for a one-line
    /// "could-parallelise" summary in the plan render.
    pub fn parallel_group_count(&self) -> usize {
        self.groups.iter().filter(|g| g.members.len() > 1).count()
    }

    /// Largest group size. `1` when nothing is parallelisable.
    pub fn max_group_size(&self) -> usize {
        self.groups
            .iter()
            .map(|g| g.members.len())
            .max()
            .unwrap_or(1)
    }
}

/// Greedy plan-order grouping. See module docs.
pub fn analyze(plan: &CoderPlan) -> StepDag {
    if plan.steps.is_empty() {
        return StepDag::default();
    }
    let mut groups: Vec<StepGroup> = Vec::new();
    let mut current = StepGroup { members: Vec::new() };
    let mut current_targets: BTreeSet<PathBuf> = BTreeSet::new();
    for (i, step) in plan.steps.iter().enumerate() {
        if must_serialize(step, &current_targets) {
            // Close out whatever group was open …
            if !current.members.is_empty() {
                groups.push(std::mem::take(&mut current));
                current_targets.clear();
            }
            // … and seal this step into a group of its own. The next
            // step starts a fresh open group — opaque ops (Run /
            // Investigate / target-less edits) don't get to absorb
            // their neighbours.
            groups.push(StepGroup { members: vec![i] });
            continue;
        }
        current.members.push(i);
        current_targets.extend(step.target_files.iter().cloned());
    }
    if !current.members.is_empty() {
        groups.push(current);
    }
    StepDag { groups }
}

/// Whether `step` must close out the current group (i.e. cannot be
/// added in parallel with the steps already in `current_targets`).
fn must_serialize(step: &CoderStep, current_targets: &BTreeSet<PathBuf>) -> bool {
    // Run / Investigate intents are opaque (shell commands, code
    // reading) — we don't know their side-effects, so don't reorder
    // around them. Same for steps with no declared targets.
    if matches!(step.intent, StepIntent::Run | StepIntent::Investigate)
        || step.target_files.is_empty()
    {
        return true;
    }
    // Edit / Create / Other with targets: parallel-eligible iff the
    // targets are fully disjoint from the open group.
    step.target_files
        .iter()
        .any(|t| current_targets.contains(t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coder::decomposer::{CoderStep, StepIntent};

    fn step(intent: StepIntent, targets: &[&str]) -> CoderStep {
        CoderStep {
            description: String::new(),
            intent,
            target_files: targets.iter().map(PathBuf::from).collect(),
            hints: Vec::new(),
        }
    }

    fn plan(steps: Vec<CoderStep>) -> CoderPlan {
        CoderPlan {
            summary: String::new(),
            steps,
            confidence: 0.0,
            author: String::new(),
        }
    }

    #[test]
    fn empty_plan_yields_empty_dag() {
        let d = analyze(&plan(vec![]));
        assert!(d.groups.is_empty());
        assert_eq!(d.max_group_size(), 1);
    }

    #[test]
    fn disjoint_edits_collapse_into_one_group() {
        let d = analyze(&plan(vec![
            step(StepIntent::Edit, &["src/a.rs"]),
            step(StepIntent::Edit, &["src/b.rs"]),
            step(StepIntent::Edit, &["src/c.rs"]),
        ]));
        assert_eq!(d.groups.len(), 1);
        assert_eq!(d.groups[0].members, vec![0, 1, 2]);
    }

    #[test]
    fn overlap_closes_current_group() {
        // [a, b] go in group 0; the third step also touches a,
        // forcing a new group.
        let d = analyze(&plan(vec![
            step(StepIntent::Edit, &["src/a.rs"]),
            step(StepIntent::Edit, &["src/b.rs"]),
            step(StepIntent::Edit, &["src/a.rs"]),
        ]));
        assert_eq!(d.groups.len(), 2);
        assert_eq!(d.groups[0].members, vec![0, 1]);
        assert_eq!(d.groups[1].members, vec![2]);
    }

    #[test]
    fn investigate_and_run_steps_are_their_own_group() {
        // Run / Investigate are opaque — they get their own group,
        // and the next step starts a fresh open group it can't
        // join.
        let d = analyze(&plan(vec![
            step(StepIntent::Edit, &["src/a.rs"]),
            step(StepIntent::Investigate, &["src/b.rs"]),
            step(StepIntent::Edit, &["src/c.rs"]),
            step(StepIntent::Run, &[]),
            step(StepIntent::Edit, &["src/d.rs"]),
        ]));
        assert_eq!(d.groups.len(), 5);
        for (i, g) in d.groups.iter().enumerate() {
            assert_eq!(g.members, vec![i]);
        }
    }

    #[test]
    fn empty_targets_close_group() {
        let d = analyze(&plan(vec![
            step(StepIntent::Edit, &["src/a.rs"]),
            // Edit with no declared targets — opaque, so it gets its
            // own group.
            step(StepIntent::Edit, &[]),
            step(StepIntent::Edit, &["src/b.rs"]),
        ]));
        assert_eq!(d.groups.len(), 3);
    }

    #[test]
    fn group_of_lookup() {
        let d = analyze(&plan(vec![
            step(StepIntent::Edit, &["a.rs"]),
            step(StepIntent::Edit, &["b.rs"]),
            step(StepIntent::Edit, &["a.rs"]),
        ]));
        assert_eq!(d.group_of(0), Some(0));
        assert_eq!(d.group_of(1), Some(0));
        assert_eq!(d.group_of(2), Some(1));
        assert_eq!(d.group_of(99), None);
    }

    #[test]
    fn parallel_summary_metrics() {
        let d = analyze(&plan(vec![
            step(StepIntent::Edit, &["a.rs"]),
            step(StepIntent::Edit, &["b.rs"]),
            step(StepIntent::Edit, &["c.rs"]),
            step(StepIntent::Edit, &["a.rs"]),
        ]));
        // Groups: [0,1,2], [3].
        assert_eq!(d.parallel_group_count(), 1);
        assert_eq!(d.max_group_size(), 3);
    }
}
