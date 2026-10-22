//! A line-level three-way merge, for a dirty buffer whose file another
//! program changed (`Buffer::check_disk`): `base` is the file as the
//! buffer last read it, `ours` the buffer's text, `theirs` the file now.
//!
//! The rule is deliberately small. Each side's changes against `base` are
//! hunks: a replaced range of base lines (an insert is an empty range).
//! Their hunk merges when it keeps clear of every one of ours - at least
//! one unchanged base line between them; touching is overlapping. A hunk
//! ours already made (the same base range, the same new lines) is not a
//! change to take. **All or nothing**: when every remaining hunk of
//! theirs is clear the result is ours with them applied, else
//! [`Merge3::Conflict`] and nothing changes. No character-level merge.

use std::ops::Range;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, TextDiff};

/// How long one line diff may run before it settles for a coarser (still
/// correct) answer: bigger hunks, so more conflicts, never a wrong merge.
const DIFF_DEADLINE: Duration = Duration::from_millis(250);

/// What [`merge3`] made of the three texts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merge3 {
    /// Every change of theirs lands clear of ours: the merged text, and
    /// how many of their hunks it took (one ours already made is not
    /// counted).
    Clean(String, usize),
    /// A hunk of theirs touches one of ours: nothing merged.
    Conflict {
        /// Our hunks against the base.
        ours_hunks: usize,
        /// Their hunks against the base (the ones ours lacks).
        theirs_hunks: usize,
    },
}

/// One side's change: base lines `base` replaced by `lines`.
#[derive(Debug)]
struct Hunk<'a> {
    base: Range<usize>,
    lines: Vec<&'a str>,
}

/// `base` against `side`, line by line (a line keeps its `\n`): the base's
/// lines and the side's hunks, in base order, disjoint.
fn hunks<'a>(base: &'a str, side: &'a str) -> (Vec<&'a str>, Vec<Hunk<'a>>) {
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .deadline(Instant::now() + DIFF_DEADLINE)
        .diff_lines(base, side);
    let new = diff.new_slices();
    let mut out: Vec<Hunk<'a>> = Vec::new();
    let mut side_end = usize::MAX;
    for op in diff.ops() {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (o, n) = (op.old_range(), op.new_range());
        match out.last_mut() {
            // A delete next to an insert is one replaced range.
            Some(h) if h.base.end == o.start && side_end == n.start => {
                h.base.end = o.end;
                h.lines.extend_from_slice(&new[n.clone()]);
            }
            _ => out.push(Hunk {
                base: o,
                lines: new[n.clone()].to_vec(),
            }),
        }
        side_end = n.end;
    }
    (diff.old_slices().to_vec(), out)
}

/// The first of `hs` (sorted, disjoint) whose range ends at or after `at`.
fn first_ending_at_or_after(hs: &[Hunk<'_>], at: usize) -> Option<usize> {
    let i = hs.partition_point(|h| h.base.end < at);
    (i < hs.len()).then_some(i)
}

/// Merge `theirs` into `ours`, both edits of `base` (see the module doc).
#[must_use]
pub fn merge3(base: &str, ours: &str, theirs: &str) -> Merge3 {
    let (base_lines, ours_h) = hunks(base, ours);
    let (_, theirs_h) = hunks(base, theirs);
    // A change ours already made (both sides typed the same fix).
    let theirs_h: Vec<Hunk<'_>> = theirs_h
        .into_iter()
        .filter(|t| {
            let i = ours_h.partition_point(|o| o.base.start < t.base.start);
            !ours_h[i..]
                .iter()
                .take_while(|o| o.base.start == t.base.start)
                .any(|o| o.base == t.base && o.lines == t.lines)
        })
        .collect();
    // Clear of ours: no hunk of ours within one line. Ours are sorted and
    // disjoint, so the first one ending at or after `t.start - 1` is the
    // only candidate.
    let touches = |t: &Hunk<'_>| {
        first_ending_at_or_after(&ours_h, t.base.start)
            .is_some_and(|i| ours_h[i].base.start <= t.base.end)
    };
    if theirs_h.iter().any(touches) {
        return Merge3::Conflict {
            ours_hunks: ours_h.len(),
            theirs_hunks: theirs_h.len(),
        };
    }
    let applied = theirs_h.len();
    let mut all: Vec<&Hunk<'_>> = ours_h.iter().chain(theirs_h.iter()).collect();
    all.sort_by_key(|h| (h.base.start, h.base.end));
    let mut out = String::with_capacity(ours.len().max(theirs.len()));
    let mut pos = 0;
    for h in all {
        base_lines[pos..h.base.start]
            .iter()
            .for_each(|l| out.push_str(l));
        h.lines.iter().for_each(|l| out.push_str(l));
        pos = h.base.end;
    }
    base_lines[pos..].iter().for_each(|l| out.push_str(l));
    Merge3::Clean(out, applied)
}

/// Where row `row` of `from` is in `to` (0-based): an unchanged line
/// follows its text, a changed one goes to the start of what replaced it.
#[must_use]
pub fn map_row(from: &str, to: &str, row: usize) -> usize {
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .deadline(Instant::now() + DIFF_DEADLINE)
        .diff_lines(from, to);
    for op in diff.ops() {
        let (o, n) = (op.old_range(), op.new_range());
        if row < o.end {
            return match op {
                DiffOp::Equal { .. } => n.start + (row - o.start),
                _ => n.start,
            };
        }
    }
    // Past the last line (the empty row after a final newline).
    let delta = diff.new_slices().len() as isize - diff.old_slices().len() as isize;
    (row as isize + delta).max(0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(base: &str, ours: &str, theirs: &str) -> (String, usize) {
        match merge3(base, ours, theirs) {
            Merge3::Clean(t, n) => (t, n),
            c => panic!("expected a clean merge, got {c:?}"),
        }
    }

    const BASE: &str = "a\nb\nc\nd\ne\nf\ng\n";

    #[test]
    fn theirs_above_ours() {
        let ours = "a\nb\nc\nd\nE\nf\ng\n";
        let theirs = "A\nb\nc\nd\ne\nf\ng\n";
        assert_eq!(
            clean(BASE, ours, theirs),
            ("A\nb\nc\nd\nE\nf\ng\n".into(), 1)
        );
    }

    #[test]
    fn theirs_below_ours() {
        let ours = "A\nb\nc\nd\ne\nf\ng\n";
        let theirs = "a\nb\nc\nd\ne\nF\nG\nh\n";
        assert_eq!(
            clean(BASE, ours, theirs),
            ("A\nb\nc\nd\ne\nF\nG\nh\n".into(), 1)
        );
    }

    #[test]
    fn theirs_between_ours() {
        let ours = "A\nb\nc\nd\ne\nf\nG\n";
        let theirs = "a\nb\nc\nD\nd2\ne\nf\ng\n";
        assert_eq!(
            clean(BASE, ours, theirs),
            ("A\nb\nc\nD\nd2\ne\nf\nG\n".into(), 1)
        );
    }

    #[test]
    fn several_hunks_on_each_side() {
        let ours = "A\nb\nc\nD\ne\nf\nG\n";
        let theirs = "a\nB\nc\nd\ne\nF\ng\n";
        // B touches A (adjacent rows): a conflict.
        assert!(matches!(
            merge3(BASE, ours, theirs),
            Merge3::Conflict { .. }
        ));
        let base = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let ours = "one\n2\n3\n4\nfive\n6\n7\n8\n9\n";
        let theirs = "1\n2\nthree\n4\n5\n6\nseven\n8\nnine\n";
        assert_eq!(
            clean(base, ours, theirs),
            ("one\n2\nthree\n4\nfive\n6\nseven\n8\nnine\n".into(), 3)
        );
    }

    #[test]
    fn the_same_edit_on_both_sides_is_taken_once() {
        let ours = "a\nb\nX\nd\ne\nf\ng\n";
        assert_eq!(clean(BASE, ours, ours), (ours.into(), 0));
        // ... next to one of theirs that is new.
        let theirs = "a\nb\nX\nd\ne\nf\ng\nh\n";
        assert_eq!(clean(BASE, ours, theirs), (theirs.into(), 1));
    }

    #[test]
    fn an_overlap_is_a_conflict() {
        let ours = "a\nb\nours\nd\ne\nf\ng\n";
        let theirs = "a\nb\ntheirs\nd\ne\nf\ng\n";
        assert_eq!(
            merge3(BASE, ours, theirs),
            Merge3::Conflict {
                ours_hunks: 1,
                theirs_hunks: 1
            }
        );
        // Touching: their edit on the row right below ours.
        let theirs = "a\nb\nc\nD\ne\nf\ng\n";
        assert!(matches!(
            merge3(BASE, ours, theirs),
            Merge3::Conflict { .. }
        ));
        // Both insert at the same place.
        let ours = "a\nb\nc\nx\nd\ne\nf\ng\n";
        let theirs = "a\nb\nc\ny\nd\ne\nf\ng\n";
        assert!(matches!(
            merge3(BASE, ours, theirs),
            Merge3::Conflict { .. }
        ));
    }

    #[test]
    fn one_line_between_is_enough() {
        let ours = "a\nB\nc\nd\ne\nf\ng\n";
        let theirs = "a\nb\nc\nD\ne\nf\ng\n";
        assert_eq!(
            clean(BASE, ours, theirs),
            ("a\nB\nc\nD\ne\nf\ng\n".into(), 1)
        );
    }

    #[test]
    fn theirs_appends_while_ours_edits_the_top() {
        let ours = "use x;\na\nb\nc\nd\ne\nf\ng\n";
        let theirs = "a\nb\nc\nd\ne\nf\ng\nfn more() {}\n\nfn again() {}\n";
        assert_eq!(
            clean(BASE, ours, theirs),
            (
                "use x;\na\nb\nc\nd\ne\nf\ng\nfn more() {}\n\nfn again() {}\n".into(),
                1
            )
        );
    }

    #[test]
    fn theirs_deletes_a_block_ours_did_not_touch() {
        let ours = "A\nb\nc\nd\ne\nf\ng\n";
        let theirs = "a\nb\nf\ng\n";
        assert_eq!(clean(BASE, ours, theirs), ("A\nb\nf\ng\n".into(), 1));
    }

    #[test]
    fn a_missing_final_newline_is_a_change_of_the_last_line() {
        // Their last line gains its newline and a new line: clear of ours.
        let base = "a\nb\nc\nd";
        let ours = "A\nb\nc\nd";
        let theirs = "a\nb\nc\nd\ne\n";
        assert_eq!(clean(base, ours, theirs), ("A\nb\nc\nd\ne\n".into(), 1));
    }

    #[test]
    fn empty_texts() {
        assert_eq!(clean("", "", "x\n"), ("x\n".into(), 1));
        assert_eq!(clean("", "x\n", ""), ("x\n".into(), 0));
        assert!(matches!(merge3("", "x\n", "y\n"), Merge3::Conflict { .. }));
    }

    #[test]
    fn map_row_follows_inserted_and_deleted_lines() {
        let from = "a\nb\nc\nd\n";
        assert_eq!(map_row(from, "x\ny\na\nb\nc\nd\n", 2), 4);
        assert_eq!(map_row(from, "b\nc\nd\n", 2), 1);
        // A changed row goes to the start of what replaced it.
        assert_eq!(map_row(from, "a\nB\nc\nd\n", 1), 1);
        // The empty row after the final newline.
        assert_eq!(map_row(from, "x\na\nb\nc\nd\n", 4), 5);
    }

    /// PROBE: `merge3` on a 10k-line file with three hunks a side.
    /// `cargo test -p kludge-buffer --release merge3_probe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn merge3_probe_ten_thousand_lines() {
        let base: Vec<String> = (0..10_000)
            .map(|i| format!("    let v{i} = compute({i});"))
            .collect();
        let edit = |rows: &[usize], tag: &str| {
            let mut v = base.clone();
            for &r in rows {
                v[r] = format!("{} // {tag}", v[r]);
            }
            v.join("\n") + "\n"
        };
        let b = base.join("\n") + "\n";
        let ours = edit(&[100, 5_000, 9_900], "ours");
        let theirs = edit(&[2_000, 7_000, 9_000], "theirs");
        let runs = 20;
        let t = Instant::now();
        let mut n = 0;
        for _ in 0..runs {
            if let Merge3::Clean(_, k) = merge3(&b, &ours, &theirs) {
                n = k;
            }
        }
        let per = t.elapsed() / runs;
        assert_eq!(n, 3);
        eprintln!("PROBE merge3 10k lines, 3 hunks a side: {per:?} per merge");
        let Merge3::Clean(merged, _) = merge3(&b, &ours, &theirs) else {
            unreachable!()
        };
        let t = Instant::now();
        for _ in 0..runs {
            assert_eq!(map_row(&ours, &merged, 5_000), 5_000);
        }
        eprintln!(
            "PROBE map_row 10k lines (the cursor after a merge): {:?}",
            t.elapsed() / runs
        );
    }
}
