//! The transcript as the chat pane draws it, laid out once and kept.
//!
//! Drawing the chat used to turn every entry into lines and word-wrap
//! the whole transcript on every frame (ratatui's `Paragraph` wraps
//! every row above the scroll offset to find it). A keystroke in the
//! chat input redraws the pane, so typing cost grew with the
//! conversation: 23 ms a key at 200 exchanges, 228 ms at 2,000.
//!
//! Now the transcript is a [`Transcript`] whose every mutable access
//! moves its revision, and each view keeps a [`Layout`]: the entries'
//! lines and the exact wrapped height of each line at the view's width.
//! A frame whose transcript and width did not move reuses it and hands
//! ratatui only the lines on screen ([`Layout::window`]). When the
//! transcript moved (a token streaming in), each entry is laid out again
//! and an entry whose lines came out equal keeps its heights, so only
//! what changed is wrapped.
//!
//! Lines wrap independently of one another (ratatui's `WordWrapper`
//! takes them one at a time), so a window of lines scrolled by the rows
//! above it inside its first line draws exactly what the whole
//! paragraph scrolled to the same offset draws; `tests` pins that.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

use super::{Entry, entry_lines};

/// Revisions come from one counter for the process, so two panes never
/// share one and a view's cache can never match another pane's text.
static NEXT_REV: AtomicU64 = AtomicU64::new(1);

fn next_rev() -> u64 {
    NEXT_REV.fetch_add(1, Ordering::Relaxed)
}

/// The shared transcript. Reads go through `Deref`; every mutable
/// access (`push`, `iter_mut`, `insert`, `clear`, ...) goes through
/// `DerefMut`, which moves [`Transcript::rev`] - a borrow that changes
/// nothing only costs the next frame a re-layout.
pub(super) struct Transcript {
    entries: Vec<Entry>,
    rev: u64,
}

impl Transcript {
    pub(super) fn new(entries: Vec<Entry>) -> Self {
        Self {
            entries,
            rev: next_rev(),
        }
    }

    /// Moves on every mutable access.
    pub(super) fn rev(&self) -> u64 {
        self.rev
    }
}

impl Deref for Transcript {
    type Target = Vec<Entry>;
    fn deref(&self) -> &Vec<Entry> {
        &self.entries
    }
}

impl DerefMut for Transcript {
    fn deref_mut(&mut self) -> &mut Vec<Entry> {
        self.rev = next_rev();
        &mut self.entries
    }
}

/// Rows `line` takes when word-wrapped at `width`, as `Paragraph` with
/// `Wrap { trim: false }` lays it out.
pub(super) fn line_rows(line: &Line<'static>, width: u16) -> usize {
    if width == 0 {
        return 1;
    }
    Paragraph::new(line.clone())
        .wrap(Wrap { trim: false })
        .line_count(width)
}

/// One entry laid out: its lines and each line's wrapped height.
struct LaidOut {
    lines: Vec<Line<'static>>,
    heights: Vec<usize>,
    rows: usize,
}

impl LaidOut {
    fn new(lines: Vec<Line<'static>>, width: u16) -> Self {
        let heights: Vec<usize> = lines.iter().map(|l| line_rows(l, width)).collect();
        let rows = heights.iter().sum();
        Self {
            lines,
            heights,
            rows,
        }
    }
}

/// A view's laid-out transcript (per view: each terminal has its own
/// width).
#[derive(Default)]
pub(crate) struct Layout {
    rev: Option<u64>,
    width: u16,
    entries: Vec<LaidOut>,
    total: usize,
    /// Entries laid out (wrapped) since the view was made. For tests.
    wraps: usize,
}

impl Layout {
    /// Bring the layout up to `transcript` at `width`. Nothing to do when
    /// neither moved; else every entry's lines are rebuilt and only the
    /// entries whose lines changed (or all, for a new width) re-wrapped.
    pub(super) fn update(&mut self, transcript: &Transcript, width: u16) {
        if self.rev == Some(transcript.rev()) && self.width == width {
            return;
        }
        let same_width = self.width == width;
        let mut old = std::mem::take(&mut self.entries).into_iter();
        let mut entries = Vec::with_capacity(transcript.len());
        for entry in transcript.iter() {
            let lines = entry_lines(entry);
            match old.next() {
                Some(prev) if same_width && prev.lines == lines => entries.push(prev),
                _ => {
                    self.wraps += 1;
                    entries.push(LaidOut::new(lines, width));
                }
            }
        }
        self.total = entries.iter().map(|e| e.rows).sum();
        self.entries = entries;
        self.rev = Some(transcript.rev());
        self.width = width;
    }

    /// Wrapped rows of the whole transcript at the last `update`'s width.
    pub(super) fn total(&self) -> usize {
        self.total
    }

    /// Entries wrapped since the view was made (a frame that reuses the
    /// layout adds none). For tests.
    #[cfg(test)]
    pub(crate) fn wraps(&self) -> usize {
        self.wraps
    }

    /// The lines that cover rows `top .. top + height` of the transcript
    /// followed by `tail`, and how many rows of the first of them lie
    /// above `top` (the `Paragraph` scroll that puts row `top` first).
    pub(super) fn window(
        &self,
        tail: &[(Line<'static>, usize)],
        top: usize,
        height: usize,
    ) -> (Vec<Line<'static>>, usize) {
        // Whole entries above `top` are stepped over by their row count.
        let mut row = 0usize;
        let mut first = 0usize;
        for e in &self.entries {
            if row + e.rows > top {
                break;
            }
            row += e.rows;
            first += 1;
        }
        let lines = self.entries[first..]
            .iter()
            .flat_map(|e| e.lines.iter().zip(e.heights.iter().copied()))
            .chain(tail.iter().map(|(l, h)| (l, *h)));
        let mut out = Vec::new();
        let mut skip = 0usize;
        for (line, h) in lines {
            if row + h <= top {
                row += h;
                continue;
            }
            if out.is_empty() {
                skip = top.saturating_sub(row);
            }
            out.push(line.clone());
            row += h;
            if row >= top + height {
                break;
            }
        }
        (out, skip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Style;
    use ratatui::text::Span;

    fn sample() -> Transcript {
        let long = "lorem ipsum dolor sit amet, ".repeat(9);
        let mut v = Vec::new();
        for i in 0..40 {
            v.push(Entry::User(format!("question {i}: {long}")));
            v.push(Entry::Assistant {
                agent: "echo".into(),
                body: format!(
                    "answer {i}\n\n    code line {i}\n{long}{long}\nwordwithoutanybreakwordwithoutanybreakwordwithoutanybreakwordwithoutanybreak\nend"
                ),
                streaming: i == 39,
                plan: None,
                turn_id: 0,
                broadcast_role: None,
                usage: None,
            });
            v.push(Entry::System(String::new()));
        }
        Transcript::new(v)
    }

    fn draw(lines: Vec<Line<'static>>, skip: usize, w: u16, h: u16) -> ratatui::buffer::Buffer {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((skip as u16, 0)),
                f.area(),
            )
        })
        .unwrap();
        term.backend().buffer().clone()
    }

    /// The window draws exactly what the whole transcript scrolled to the
    /// same row draws, at every width and offset tried, and the total is
    /// the whole paragraph's wrapped height.
    #[test]
    fn the_window_draws_what_the_whole_paragraph_draws() {
        let t = sample();
        let queued = Line::from(Span::styled("[1 attachment(s) queued]", Style::default()));
        for w in [7u16, 20, 33, 80, 200] {
            let mut layout = Layout::default();
            layout.update(&t, w);
            let tail = [(queued.clone(), line_rows(&queued, w))];
            let mut all: Vec<Line<'static>> = t.iter().flat_map(entry_lines).collect();
            all.extend(tail.iter().map(|(l, _)| l.clone()));
            let whole = Paragraph::new(all.clone())
                .wrap(Wrap { trim: false })
                .line_count(w);
            let total = layout.total() + tail.iter().map(|(_, h)| h).sum::<usize>();
            assert_eq!(total, whole, "width {w}");
            let h = 12u16;
            for top in (0..total)
                .step_by(7)
                .chain([total.saturating_sub(h as usize)])
            {
                if top > u16::MAX as usize {
                    break;
                }
                let (lines, skip) = layout.window(&tail, top, h as usize);
                assert_eq!(
                    draw(lines, skip, w, h),
                    draw(all.clone(), top, w, h),
                    "width {w} top {top}"
                );
            }
        }
    }

    /// A frame with nothing new wraps nothing; a token re-wraps only the
    /// entry it grew; a new width re-wraps everything.
    #[test]
    fn only_what_changed_is_wrapped_again() {
        let mut t = sample();
        let n = t.len();
        let mut layout = Layout::default();
        layout.update(&t, 80);
        assert_eq!(layout.wraps, n);
        layout.update(&t, 80);
        assert_eq!(
            layout.wraps, n,
            "same transcript, same width: nothing wrapped"
        );
        if let Some(Entry::Assistant { body, .. }) = t.iter_mut().rev().nth(1) {
            body.push_str(" more tokens");
        }
        layout.update(&t, 80);
        assert_eq!(layout.wraps, n + 1, "one entry grew: one entry wrapped");
        layout.update(&t, 60);
        assert_eq!(layout.wraps, 2 * n + 1, "a new width wraps everything");
    }

    #[test]
    fn every_mutable_access_moves_the_rev() {
        let mut t = Transcript::new(Vec::new());
        let r0 = t.rev();
        let _ = t.len();
        assert_eq!(t.rev(), r0, "a read leaves it");
        t.push(Entry::System("x".into()));
        let r1 = t.rev();
        assert_ne!(r1, r0);
        t.clear();
        assert_ne!(t.rev(), r1);
        assert_ne!(
            Transcript::new(Vec::new()).rev(),
            t.rev(),
            "unique per process"
        );
    }
}
