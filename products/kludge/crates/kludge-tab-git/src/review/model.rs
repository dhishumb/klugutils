//! The review view's section model: one [`Section`] per changed file,
//! each laid out as a short list of [`Seg`]ments (header, context runs,
//! folds, removed / added runs) derived from the file's [`Run`]s and its
//! fold state. A segment covers any number of rows, so a 20k-row file
//! diff is a handful of segments; [`Document::rows`] walks them lazily
//! and yields only the rows a window asks for.

use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    hash::Hash,
    sync::Arc,
    time::Instant,
};

use ratatui::style::Style;

/// Context lines kept around every change (git's default `-U3`).
pub const CONTEXT: u32 = 3;
/// Lines one `x` on a fold reveals on each side.
pub const EXPAND_STEP: u32 = 20;
/// A section that has been waiting this long shows `... diffing`.
pub const SLOW_DIFF_MS: u128 = 200;

/// Where one side of a file's text comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Side {
    /// Absent (an added file's old side, a deleted file's new side).
    Empty,
    /// A blob in the object store (commit, index or stash side).
    Blob(String),
    /// The work-tree file at this repo-relative path.
    Worktree(String),
    /// A conflicted work-tree file with every block replaced by its
    /// ours lines (`theirs: false`) or its theirs lines.
    Conflict { path: String, theirs: bool },
}

/// Identity of one side's content: the cache key for diffs and highlights.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BlobKey {
    Empty,
    Oid(String),
    Work {
        path: String,
        mtime_ns: u128,
        len: u64,
    },
    /// One side of a conflicted work-tree file ([`Side::Conflict`]).
    Conflict {
        path: String,
        mtime_ns: u128,
        len: u64,
        theirs: bool,
    },
}

/// One changed file, as listed by `git diff --raw --numstat`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// `M` / `A` / `D` / `R` / `C` / `T`, or `?` for untracked.
    pub status: char,
    pub path: String,
    /// The pre-rename path, for `R` / `C` entries.
    pub old_path: Option<String>,
    /// `None` until known (untracked files are counted when diffed).
    pub added: Option<u32>,
    pub deleted: Option<u32>,
    pub binary: bool,
    pub old: Side,
    pub new: Side,
    pub old_mode: String,
    pub new_mode: String,
}

/// An aligned stretch of the two texts: identical lines, or a block of
/// removed lines followed by a block of added lines. Indices are 0-based
/// line numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Equal {
        old: u32,
        new: u32,
        len: u32,
    },
    Change {
        old: u32,
        old_len: u32,
        new: u32,
        new_len: u32,
    },
}

/// A git-style hunk: the change runs `first_run..=last_run` plus
/// [`CONTEXT`] lines either side. Starts are 0-based, lengths include
/// the context. Staging and `J`/`K` work in these units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub first_run: usize,
    pub last_run: usize,
    pub old_start: u32,
    pub old_len: u32,
    pub new_start: u32,
    pub new_len: u32,
}

/// A text with a line index. Lines keep their `\n` for diffing
/// ([`Text::raw`]) so a missing final newline counts as a change.
#[derive(Debug)]
pub struct Text {
    pub src: Arc<str>,
    starts: Vec<u32>,
}

impl Text {
    /// Index `src` by line.
    pub fn new(src: Arc<str>) -> Self {
        let mut starts = vec![0u32];
        for (i, b) in src.bytes().enumerate() {
            if b == b'\n' && i + 1 < src.len() {
                starts.push(i as u32 + 1);
            }
        }
        if src.is_empty() {
            starts.clear();
        }
        starts.push(src.len() as u32);
        Self { src, starts }
    }

    /// Number of lines.
    pub fn len(&self) -> u32 {
        (self.starts.len() - 1) as u32
    }

    /// Whether the text has no lines.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Line `i` including its newline, if it has one.
    pub fn raw(&self, i: u32) -> &str {
        let (a, b) = (self.starts[i as usize], self.starts[i as usize + 1]);
        &self.src[a as usize..b as usize]
    }

    /// Line `i` without its line terminator.
    pub fn line(&self, i: u32) -> &str {
        self.raw(i).trim_end_matches(['\n', '\r'])
    }

    /// True when line `i` is the last one and has no trailing newline.
    pub fn missing_newline(&self, i: u32) -> bool {
        i + 1 == self.len() && !self.raw(i).ends_with('\n')
    }
}

/// Syntax colour for one side: per-line `(start, end, style)` byte runs
/// relative to the line start. Flat, so a big file is two allocations.
#[derive(Debug, Default)]
pub struct Highlight {
    spans: Vec<(u32, u32, Style)>,
    line_start: Vec<u32>,
}

impl Highlight {
    /// Highlight `text` with the grammar picked from `path`.
    pub fn build(text: &Text, path: &str) -> Self {
        let first = if text.is_empty() { "" } else { text.line(0) };
        let syntax = kludge_buffer::syntax::syntax_for(std::path::Path::new(path), first);
        let lines = kludge_buffer::syntax::highlight_text(&text.src, syntax);
        let mut spans = Vec::new();
        let mut line_start = Vec::with_capacity(lines.len() + 1);
        for runs in lines {
            line_start.push(spans.len() as u32);
            let mut at = 0u32;
            for (piece, style) in runs {
                let end = at + piece.len() as u32;
                spans.push((at, end, style));
                at = end;
            }
        }
        line_start.push(spans.len() as u32);
        Self { spans, line_start }
    }

    /// The styled runs of line `i` (empty past the end).
    pub fn line(&self, i: u32) -> &[(u32, u32, Style)] {
        let i = i as usize;
        if i + 1 >= self.line_start.len() {
            return &[];
        }
        &self.spans[self.line_start[i] as usize..self.line_start[i + 1] as usize]
    }
}

/// One file's diff, computed in-process from its two texts.
#[derive(Debug)]
pub struct FileDiff {
    pub old: Arc<Text>,
    pub new: Arc<Text>,
    pub runs: Arc<[Run]>,
    pub hunks: Arc<[Hunk]>,
    pub old_hl: Option<Arc<Highlight>>,
    pub new_hl: Option<Arc<Highlight>>,
    pub binary: bool,
    pub added: u32,
    pub deleted: u32,
    /// Whether highlighting ran (or was skipped as too big): a diff with
    /// this false gets a second, colouring pass on the worker.
    pub hl_done: bool,
    /// A conflicts-review diff (ours vs theirs): the labels and blocks.
    pub conflict: Option<Arc<crate::conflict::Info>>,
}

impl FileDiff {
    /// Line-level Myers diff of `old` against `new`.
    pub fn compute(old: Arc<str>, new: Arc<str>) -> Self {
        let old = Text::new(old);
        let new = Text::new(new);
        let a: Vec<&str> = (0..old.len()).map(|i| old.raw(i)).collect();
        let b: Vec<&str> = (0..new.len()).map(|i| new.raw(i)).collect();
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        let ops = similar::capture_diff_slices_deadline(
            similar::Algorithm::Myers,
            &a,
            &b,
            Some(deadline),
        );
        let runs = runs_from_ops(&ops);
        let hunks = hunks_from_runs(&runs, CONTEXT);
        let (mut added, mut deleted) = (0, 0);
        for r in &runs {
            if let Run::Change {
                old_len, new_len, ..
            } = r
            {
                added += new_len;
                deleted += old_len;
            }
        }
        Self {
            old: Arc::new(old),
            new: Arc::new(new),
            runs: runs.into(),
            hunks: hunks.into(),
            old_hl: None,
            new_hl: None,
            binary: false,
            added,
            deleted,
            hl_done: false,
            conflict: None,
        }
    }

    /// This diff with syntax colour attached (texts and runs shared).
    pub fn with_highlight(
        &self,
        old_hl: Option<Arc<Highlight>>,
        new_hl: Option<Arc<Highlight>>,
    ) -> Self {
        Self {
            old: self.old.clone(),
            new: self.new.clone(),
            runs: self.runs.clone(),
            hunks: self.hunks.clone(),
            old_hl,
            new_hl,
            binary: self.binary,
            added: self.added,
            deleted: self.deleted,
            hl_done: true,
            conflict: self.conflict.clone(),
        }
    }

    /// A one-row placeholder for a binary file.
    pub fn binary() -> Self {
        Self {
            old: Arc::new(Text::new(Arc::from(""))),
            new: Arc::new(Text::new(Arc::from(""))),
            runs: Arc::from(Vec::new()),
            hunks: Arc::from(Vec::new()),
            old_hl: None,
            new_hl: None,
            binary: true,
            added: 0,
            deleted: 0,
            hl_done: true,
            conflict: None,
        }
    }
}

/// Fold `similar`'s ops into alternating equal / change runs; adjacent
/// delete / insert / replace ops merge into one change.
pub fn runs_from_ops(ops: &[similar::DiffOp]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for op in ops {
        let (tag, or, nr) = op.as_tag_tuple();
        let (o, n) = (or.start as u32, nr.start as u32);
        let (ol, nl) = (or.len() as u32, nr.len() as u32);
        if tag == similar::DiffTag::Equal {
            if ol == 0 {
                continue;
            }
            match out.last_mut() {
                Some(Run::Equal { len, .. }) => *len += ol,
                _ => out.push(Run::Equal {
                    old: o,
                    new: n,
                    len: ol,
                }),
            }
            continue;
        }
        if ol == 0 && nl == 0 {
            continue;
        }
        match out.last_mut() {
            Some(Run::Change {
                old_len, new_len, ..
            }) => {
                *old_len += ol;
                *new_len += nl;
            }
            _ => out.push(Run::Change {
                old: o,
                old_len: ol,
                new: n,
                new_len: nl,
            }),
        }
    }
    out
}

/// Group change runs into hunks the way git does: changes closer than
/// `2 * ctx` unchanged lines share a hunk.
pub fn hunks_from_runs(runs: &[Run], ctx: u32) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::new();
    let mut i = 0;
    while i < runs.len() {
        let Run::Change { .. } = runs[i] else {
            i += 1;
            continue;
        };
        let first = i;
        let mut last = i;
        let mut j = i + 1;
        while j + 1 < runs.len() {
            match (runs[j], runs[j + 1]) {
                (Run::Equal { len, .. }, Run::Change { .. }) if len <= 2 * ctx => {
                    last = j + 1;
                    j += 2;
                }
                _ => break,
            }
        }
        let (pre_old, pre_new) = match first.checked_sub(1).map(|p| runs[p]) {
            Some(Run::Equal { old, new, len }) => {
                let c = len.min(ctx);
                (old + len - c, new + len - c)
            }
            _ => match runs[first] {
                Run::Change { old, new, .. } => (old, new),
                Run::Equal { .. } => unreachable!(),
            },
        };
        let (end_old, end_new) = {
            let (mut eo, mut en) = match runs[last] {
                Run::Change {
                    old,
                    old_len,
                    new,
                    new_len,
                } => (old + old_len, new + new_len),
                Run::Equal { .. } => unreachable!(),
            };
            if let Some(Run::Equal { len, .. }) = runs.get(last + 1) {
                eo += (*len).min(ctx);
                en += (*len).min(ctx);
            }
            (eo, en)
        };
        out.push(Hunk {
            first_run: first,
            last_run: last,
            old_start: pre_old,
            old_len: end_old - pre_old,
            new_start: pre_new,
            new_len: end_new - pre_new,
        });
        i = last + 1;
    }
    out
}

/// Pair the rows of a change run for word-level highlighting: removed
/// row `k` pairs with added row `k`; the longer side's extra rows are
/// unpaired.
#[cfg(test)]
pub fn pair_rows(old_len: u32, new_len: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..old_len.min(new_len)).map(|k| (k, k))
}

/// Whether row `k` of either side of a `old_len` / `new_len` change run
/// has a partner (see [`pair_rows`]).
pub fn is_paired(old_len: u32, new_len: u32, k: u32) -> bool {
    k < old_len.min(new_len)
}

/// A byte range `(start, end)` within one line.
pub type Span = (usize, usize);

/// The changed byte ranges of a removed / added line pair, as
/// `(old ranges, new ranges)`. Tokens are identifier runs, whitespace
/// runs and single punctuation characters, so `1;` vs `2;` marks just
/// the digit.
pub fn word_changes(old: &str, new: &str) -> (Vec<Span>, Vec<Span>) {
    let a = tokens(old);
    let b = tokens(new);
    let ops = similar::capture_diff_slices(similar::Algorithm::Myers, &a, &b);
    let (mut oa, mut na) = (Vec::new(), Vec::new());
    let offs = |toks: &[&str]| {
        let mut v = Vec::with_capacity(toks.len() + 1);
        let mut at = 0;
        v.push(0);
        for t in toks {
            at += t.len();
            v.push(at);
        }
        v
    };
    let (ao, bo) = (offs(&a), offs(&b));
    for op in ops {
        let (tag, o, n) = (op.tag(), op.old_range(), op.new_range());
        if tag == similar::DiffTag::Equal {
            continue;
        }
        if !o.is_empty() {
            push_range(&mut oa, ao[o.start], ao[o.end]);
        }
        if !n.is_empty() {
            push_range(&mut na, bo[n.start], bo[n.end]);
        }
    }
    (oa, na)
}

fn push_range(v: &mut Vec<Span>, a: usize, b: usize) {
    match v.last_mut() {
        Some(last) if last.1 == a => last.1 = b,
        _ => v.push((a, b)),
    }
}

fn tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut class = 0u8;
    for (i, c) in s.char_indices() {
        let k = if c.is_alphanumeric() || c == '_' {
            1
        } else if c.is_whitespace() {
            2
        } else {
            3
        };
        if i > start && (k != class || k == 3) {
            out.push(&s[start..i]);
            start = i;
        }
        class = k;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Which side a diff row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tag {
    Ctx,
    Del,
    Add,
}

/// One segment of a section's layout. Row counts: `Header`, `Note`,
/// `Fold` are one row; `Lines` is `len` rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seg {
    Header,
    /// A one-row note: pending / binary / error / no content change.
    Note,
    /// `len` consecutive rows of run `run` starting `from` rows in.
    /// For a change run, rows `0..old_len` are removals and the rest
    /// additions; in split layout row `k` is the pair (removal `k`,
    /// addition `k`), `max(old_len, new_len)` rows.
    Lines {
        run: usize,
        from: u32,
        len: u32,
    },
    /// `hidden` unchanged lines of equal run `run`, starting `from`.
    Fold {
        run: usize,
        from: u32,
        hidden: u32,
    },
}

impl Seg {
    fn rows(&self) -> u32 {
        match self {
            Seg::Lines { len, .. } => *len,
            _ => 1,
        }
    }
}

/// The shape a section's layout is built from — kept after the texts
/// are evicted so the document doesn't reflow.
#[derive(Clone, Debug)]
pub struct Shape {
    pub runs: Arc<[Run]>,
    pub hunks: Arc<[Hunk]>,
    pub binary: bool,
    pub old_lines: u32,
    pub new_lines: u32,
    /// A conflicted file's blocks (the conflicts review).
    pub conflict: Option<Arc<crate::conflict::Info>>,
}

/// Loading state of a section's diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Load {
    Idle,
    Requested(Instant),
    Failed(String),
}

/// One file of the review document.
#[derive(Debug)]
pub struct Section {
    pub entry: FileEntry,
    pub collapsed: bool,
    pub load: Load,
    pub shape: Option<Shape>,
    pub diff: Option<Arc<FileDiff>>,
    /// Extra lines revealed at the top / bottom of each equal run, by
    /// run index.
    reveal: HashMap<usize, (u32, u32)>,
    expand_all: bool,
    /// Side-by-side layout: change runs pair their rows (see [`Seg::Lines`]).
    split: bool,
    layout: Vec<(Seg, u32)>,
    rows: u32,
    /// Set once the slow-diff note has been drawn for this request.
    pub slow_shown: bool,
    /// Bumped when the entry is replaced; results for an older
    /// generation are dropped.
    pub generation: u32,
}

impl Section {
    /// A section for `entry` with nothing loaded yet.
    pub fn new(entry: FileEntry) -> Self {
        let mut s = Self {
            entry,
            collapsed: false,
            load: Load::Idle,
            shape: None,
            diff: None,
            reveal: HashMap::new(),
            expand_all: false,
            split: false,
            layout: Vec::new(),
            rows: 0,
            slow_shown: false,
            generation: 0,
        };
        s.relayout();
        s
    }

    /// Rows this section occupies in the document.
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// Switch between unified and side-by-side layout.
    pub fn set_split(&mut self, split: bool) {
        if self.split != split {
            self.split = split;
            self.relayout();
        }
    }

    /// Install a computed diff; counts in the entry follow it.
    pub fn set_diff(&mut self, d: Arc<FileDiff>) {
        if !d.binary {
            self.entry.added = Some(d.added);
            self.entry.deleted = Some(d.deleted);
        }
        let same_shape = self
            .shape
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(&s.runs, &d.runs));
        if !same_shape {
            self.reveal.clear();
            self.expand_all = false;
        }
        self.shape = Some(Shape {
            runs: d.runs.clone(),
            hunks: d.hunks.clone(),
            binary: d.binary,
            old_lines: d.old.len(),
            new_lines: d.new.len(),
            conflict: d.conflict.clone(),
        });
        self.diff = Some(d);
        self.load = Load::Idle;
        self.slow_shown = false;
        self.relayout();
    }

    /// Forget the diff and its shape (the entry changed on disk).
    pub fn reset(&mut self, entry: FileEntry) {
        self.entry = entry;
        self.shape = None;
        self.diff = None;
        self.load = Load::Idle;
        self.reveal.clear();
        self.expand_all = false;
        self.relayout();
    }

    /// Whether this section needs a diff fetched to draw its rows.
    pub fn wants_diff(&self) -> bool {
        self.diff.is_none() && matches!(self.load, Load::Idle)
    }

    /// Expand the fold at `run`: [`EXPAND_STEP`] more lines above and below.
    pub fn expand_fold(&mut self, run: usize) {
        let e = self.reveal.entry(run).or_insert((0, 0));
        e.0 += EXPAND_STEP;
        e.1 += EXPAND_STEP;
        self.relayout();
    }

    /// Remove every fold in this section.
    pub fn expand_all(&mut self) {
        self.expand_all = true;
        self.relayout();
    }

    /// Rebuild the segment list from the shape and fold state.
    pub fn relayout(&mut self) {
        let mut segs: Vec<Seg> = vec![Seg::Header];
        if !self.collapsed {
            match &self.shape {
                None => segs.push(Seg::Note),
                Some(sh) if sh.binary => segs.push(Seg::Note),
                // A conflicted file with no block left: the note says so.
                Some(sh) if sh.conflict.as_ref().is_some_and(|c| c.spans.is_empty()) => {
                    segs.push(Seg::Note)
                }
                Some(sh) if sh.runs.is_empty() => segs.push(Seg::Note),
                Some(sh) => {
                    // A conflicted file: the marker labels under the header.
                    if sh.conflict.is_some() {
                        segs.push(Seg::Note);
                    }
                    let n = sh.runs.len();
                    for (ri, r) in sh.runs.iter().enumerate() {
                        match *r {
                            Run::Change {
                                old_len, new_len, ..
                            } => segs.push(Seg::Lines {
                                run: ri,
                                from: 0,
                                len: if self.split {
                                    old_len.max(new_len)
                                } else {
                                    old_len + new_len
                                },
                            }),
                            Run::Equal { len, .. } => {
                                if self.expand_all {
                                    segs.push(Seg::Lines {
                                        run: ri,
                                        from: 0,
                                        len,
                                    });
                                    continue;
                                }
                                let (xt, xb) = self.reveal.get(&ri).copied().unwrap_or((0, 0));
                                let top = if ri > 0 { CONTEXT } else { 0 } + xt;
                                let bot = if ri + 1 < n { CONTEXT } else { 0 } + xb;
                                if top + bot >= len {
                                    segs.push(Seg::Lines {
                                        run: ri,
                                        from: 0,
                                        len,
                                    });
                                    continue;
                                }
                                if top > 0 {
                                    segs.push(Seg::Lines {
                                        run: ri,
                                        from: 0,
                                        len: top,
                                    });
                                }
                                segs.push(Seg::Fold {
                                    run: ri,
                                    from: top,
                                    hidden: len - top - bot,
                                });
                                if bot > 0 {
                                    segs.push(Seg::Lines {
                                        run: ri,
                                        from: len - bot,
                                        len: bot,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        self.layout.clear();
        let mut at = 0;
        for s in segs {
            self.layout.push((s, at));
            at += s.rows();
        }
        self.rows = at;
    }

    /// The row kind at `local` (clamped).
    pub fn row(&self, local: u32) -> RowKind {
        let i = match self.layout.binary_search_by(|(_, start)| start.cmp(&local)) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let (seg, start) = self.layout[i.min(self.layout.len() - 1)];
        self.seg_row(seg, local - start)
    }

    fn seg_row(&self, seg: Seg, off: u32) -> RowKind {
        match seg {
            Seg::Header => RowKind::Header,
            Seg::Note => RowKind::Note,
            Seg::Fold { run, hidden, .. } => RowKind::Fold { run, hidden },
            Seg::Lines { run, from, .. } => {
                let k = from + off;
                let Some(sh) = &self.shape else {
                    return RowKind::Note;
                };
                match sh.runs[run] {
                    Run::Equal { old, new, .. } => RowKind::Line {
                        tag: Tag::Ctx,
                        run,
                        k,
                        old: Some(old + k),
                        new: Some(new + k),
                    },
                    Run::Change {
                        old,
                        old_len,
                        new,
                        new_len,
                    } if self.split => RowKind::Pair {
                        run,
                        k,
                        old: (k < old_len).then_some(old + k),
                        new: (k < new_len).then_some(new + k),
                    },
                    Run::Change {
                        old, old_len, new, ..
                    } => {
                        if k < old_len {
                            RowKind::Line {
                                tag: Tag::Del,
                                run,
                                k,
                                old: Some(old + k),
                                new: None,
                            }
                        } else {
                            let j = k - old_len;
                            RowKind::Line {
                                tag: Tag::Add,
                                run,
                                k: j,
                                old: None,
                                new: Some(new + j),
                            }
                        }
                    }
                }
            }
        }
    }

    /// Local row of the first changed line of each hunk.
    pub fn hunk_rows(&self) -> Vec<u32> {
        let Some(sh) = &self.shape else {
            return Vec::new();
        };
        sh.hunks
            .iter()
            .filter_map(|h| {
                self.layout.iter().find_map(|(s, at)| match s {
                    Seg::Lines { run, from: 0, .. } if *run == h.first_run => Some(*at),
                    _ => None,
                })
            })
            .collect()
    }

    /// The hunk a line row belongs to, by its position on its side
    /// (the old side for context and split pairs that have one).
    pub fn hunk_of(&self, row: &RowKind) -> Option<usize> {
        let sh = self.shape.as_ref()?;
        let (old, new) = match *row {
            RowKind::Line {
                tag: Tag::Add, new, ..
            } => (None, new),
            RowKind::Line { old, .. } => (old, None),
            RowKind::Pair { old, new, .. } => (old, new),
            _ => return None,
        };
        sh.hunks.iter().position(|h| match old {
            Some(o) => o >= h.old_start && o < h.old_start + h.old_len,
            None => new.is_some_and(|n| n >= h.new_start && n < h.new_start + h.new_len),
        })
    }

    /// The local row showing `kind` (a row taken from this section in
    /// either layout) in the current layout: the same logical row, so
    /// the cursor survives a unified <-> split switch. A unified removal
    /// or addition maps to its pair; a pair maps to its removal (its
    /// addition when it has no removal).
    pub fn local_of(&self, kind: RowKind) -> Option<u32> {
        let sh = self.shape.as_ref();
        let change_old_len = |run: usize| match sh.and_then(|sh| sh.runs.get(run)) {
            Some(Run::Change { old_len, .. }) => *old_len,
            _ => 0,
        };
        for &(seg, at) in &self.layout {
            match (seg, kind) {
                (Seg::Header, RowKind::Header) | (Seg::Note, RowKind::Note) => return Some(at),
                (Seg::Fold { run, .. }, RowKind::Fold { run: r, .. }) if run == r => {
                    return Some(at);
                }
                (Seg::Lines { run, from, len }, _) => {
                    let k = match kind {
                        RowKind::Line { run: r, tag, k, .. } if r == run => match tag {
                            Tag::Add if !self.split => change_old_len(run) + k,
                            _ => k,
                        },
                        RowKind::Pair { run: r, k, old, .. } if r == run => {
                            if self.split || old.is_some() {
                                k
                            } else {
                                change_old_len(run) + k
                            }
                        }
                        _ => continue,
                    };
                    if k >= from && k < from + len {
                        return Some(at + k - from);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Hidden-line counts of the layout's fold rows.
    #[cfg(test)]
    pub fn folds(&self) -> Vec<u32> {
        self.layout
            .iter()
            .filter_map(|(s, _)| match s {
                Seg::Fold { hidden, .. } => Some(*hidden),
                _ => None,
            })
            .collect()
    }

    /// Number of layout segments (the windowing test's witness).
    #[cfg(test)]
    pub fn segments(&self) -> usize {
        self.layout.len()
    }
}

/// What one document row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Header,
    Note,
    Fold {
        run: usize,
        hidden: u32,
    },
    /// A diff line. `k` is the row's index among its run's rows of the
    /// same tag (the pairing key); `old` / `new` are 0-based line numbers.
    Line {
        tag: Tag,
        run: usize,
        k: u32,
        old: Option<u32>,
        new: Option<u32>,
    },
    /// Split layout only: row `k` of change run `run`, removal `k` on
    /// the left and addition `k` on the right (the word-highlight
    /// pairing); a side past its run's length is `None` (blank).
    Pair {
        run: usize,
        k: u32,
        old: Option<u32>,
        new: Option<u32>,
    },
}

/// One row out of [`Document::rows`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocRow {
    pub sec: usize,
    pub local: u32,
    pub kind: RowKind,
}

/// The whole review: every file's section, stacked.
#[derive(Debug, Default)]
pub struct Document {
    pub sections: Vec<Section>,
    starts: Vec<u32>,
    total: u32,
    split: bool,
    /// Rows produced by [`Document::rows`] since creation. Lets a test
    /// prove the renderer never walks the whole document.
    pub built: Cell<u64>,
}

impl Document {
    /// A document over `entries`, nothing diffed yet.
    pub fn new(entries: Vec<FileEntry>) -> Self {
        let mut d = Self {
            sections: entries.into_iter().map(Section::new).collect(),
            ..Default::default()
        };
        d.reindex();
        d
    }

    /// Whether the document is laid out side by side.
    pub fn split(&self) -> bool {
        self.split
    }

    /// Lay every section out unified or side by side, and reindex.
    pub fn set_split(&mut self, split: bool) {
        self.split = split;
        for s in &mut self.sections {
            s.set_split(split);
        }
        self.reindex();
    }

    /// Recompute section offsets after any section's row count changed.
    pub fn reindex(&mut self) {
        self.starts.clear();
        let mut at = 0;
        for s in &self.sections {
            self.starts.push(at);
            at += s.rows();
        }
        self.total = at;
    }

    /// Total rows.
    pub fn total(&self) -> u32 {
        self.total
    }

    /// First global row of section `i`.
    pub fn start_of(&self, i: usize) -> u32 {
        self.starts.get(i).copied().unwrap_or(self.total)
    }

    /// `(section, local row)` of global row `g` (clamped).
    pub fn locate(&self, g: u32) -> Option<(usize, u32)> {
        if self.sections.is_empty() {
            return None;
        }
        let g = g.min(self.total.saturating_sub(1));
        let i = match self.starts.binary_search(&g) {
            Ok(mut i) => {
                while i + 1 < self.starts.len() && self.starts[i + 1] == g {
                    i += 1;
                }
                i
            }
            Err(i) => i - 1,
        };
        Some((i, g - self.starts[i]))
    }

    /// The row at global `g`.
    pub fn row(&self, g: u32) -> Option<DocRow> {
        let (sec, local) = self.locate(g)?;
        Some(DocRow {
            sec,
            local,
            kind: self.sections[sec].row(local),
        })
    }

    /// Up to `n` rows from global `start`, produced lazily.
    pub fn rows(&self, start: u32, n: usize) -> impl Iterator<Item = DocRow> + '_ {
        let end = (start as u64 + n as u64).min(self.total as u64) as u32;
        (start.min(end)..end).map(move |g| {
            self.built.set(self.built.get() + 1);
            self.row(g).expect("row in range")
        })
    }

    /// The section whose rows are at global row `g`: the sticky header's file.
    pub fn section_at(&self, g: u32) -> Option<usize> {
        self.locate(g).map(|(s, _)| s)
    }
}

/// A small least-recently-used map. `get` refreshes an entry; `put`
/// evicts the oldest past `cap`.
#[derive(Debug)]
pub struct Lru<K, V> {
    cap: usize,
    map: HashMap<K, V>,
    order: VecDeque<K>,
}

impl<K: Clone + Eq + Hash, V: Clone> Lru<K, V> {
    /// An empty map holding at most `cap` entries.
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Look up `k`, marking it most recently used.
    pub fn get(&mut self, k: &K) -> Option<V> {
        let v = self.map.get(k)?.clone();
        if let Some(i) = self.order.iter().position(|x| x == k) {
            let key = self.order.remove(i).expect("present");
            self.order.push_back(key);
        }
        Some(v)
    }

    /// Insert `k`, evicting the least recently used entry when full.
    pub fn put(&mut self, k: K, v: V) {
        if self.map.insert(k.clone(), v).is_some()
            && let Some(i) = self.order.iter().position(|x| x == &k)
        {
            self.order.remove(i);
        }
        self.order.push_back(k);
        while self.order.len() > self.cap {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }

    /// Entries held.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Forget everything (the memory rule's day-idle shed).
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str) -> FileEntry {
        FileEntry {
            status: 'M',
            path: path.into(),
            old_path: None,
            added: None,
            deleted: None,
            binary: false,
            old: Side::Empty,
            new: Side::Empty,
            old_mode: "100644".into(),
            new_mode: "100644".into(),
        }
    }

    fn numbered(n: u32, change: &[u32]) -> String {
        (1..=n)
            .map(|i| {
                if change.contains(&i) {
                    format!("changed {i}\n")
                } else {
                    format!("line {i}\n")
                }
            })
            .collect()
    }

    fn loaded(path: &str, old: &str, new: &str) -> Section {
        let mut s = Section::new(entry(path));
        s.set_diff(Arc::new(FileDiff::compute(Arc::from(old), Arc::from(new))));
        s
    }

    // 1. Pairing + word diff.
    #[test]
    fn pairing_three_removed_two_added_leaves_the_third_unpaired() {
        let d = FileDiff::compute(Arc::from("a\nb\nc\nkeep\n"), Arc::from("A\nB\nkeep\n"));
        let Run::Change {
            old_len, new_len, ..
        } = d.runs[0]
        else {
            panic!("change first")
        };
        assert_eq!((old_len, new_len), (3, 2));
        assert_eq!(
            pair_rows(old_len, new_len).collect::<Vec<_>>(),
            vec![(0, 0), (1, 1)]
        );
        assert!(is_paired(3, 2, 1) && !is_paired(3, 2, 2));
    }

    #[test]
    fn word_diff_marks_only_the_changed_token() {
        let (o, n) = word_changes("let x = 1;", "let x = 2;");
        assert_eq!(o, vec![(8, 9)]);
        assert_eq!(n, vec![(8, 9)]);
        assert_eq!(&"let x = 1;"[8..9], "1");
    }

    // 2. Folds.
    #[test]
    fn two_distant_changes_make_two_hunks_and_three_folds() {
        let s = loaded("f.txt", &numbered(400, &[]), &numbered(400, &[10, 300]));
        let sh = s.shape.as_ref().unwrap();
        assert_eq!(sh.hunks.len(), 2);
        assert_eq!(s.folds(), vec![6, 283, 97]);
    }

    #[test]
    fn x_expands_twenty_each_side_and_big_x_removes_folds() {
        let mut s = loaded("f.txt", &numbered(400, &[]), &numbered(400, &[10, 300]));
        let before = s.rows();
        let mid = s
            .layout
            .iter()
            .find_map(|(seg, _)| match seg {
                Seg::Fold {
                    run, hidden: 283, ..
                } => Some(*run),
                _ => None,
            })
            .unwrap();
        s.expand_fold(mid);
        assert_eq!(s.rows(), before + 40);
        assert_eq!(s.folds(), vec![6, 243, 97]);
        s.expand_all();
        assert!(s.folds().is_empty());
        // Header + every line of the new side plus the two removed lines.
        assert_eq!(s.rows(), 1 + 400 + 2);
    }

    // 3. Sections.
    #[test]
    fn collapsed_section_is_its_header_only() {
        let mut s = loaded("f.txt", "a\n", "b\n");
        assert!(s.rows() > 1);
        s.collapsed = true;
        s.relayout();
        assert_eq!(s.rows(), 1);
        assert_eq!(s.row(0), RowKind::Header);
    }

    #[test]
    fn section_at_names_the_file_under_a_row() {
        let mut d = Document::new(vec![entry("a.rs"), entry("b.rs")]);
        d.sections[0].set_diff(Arc::new(FileDiff::compute(
            Arc::from("x\n"),
            Arc::from("y\n"),
        )));
        d.reindex();
        let b = d.start_of(1);
        assert_eq!(d.section_at(0), Some(0));
        assert_eq!(d.section_at(b - 1), Some(0));
        assert_eq!(d.section_at(b), Some(1));
        assert_eq!(d.section_at(b + 1), Some(1));
    }

    #[test]
    fn hunk_rows_point_at_the_first_changed_line() {
        let s = loaded("f.txt", &numbered(400, &[]), &numbered(400, &[10, 300]));
        let rows = s.hunk_rows();
        assert_eq!(rows.len(), 2);
        for r in rows {
            assert!(matches!(s.row(r), RowKind::Line { tag: Tag::Del, .. }));
        }
    }

    #[test]
    fn missing_final_newline_is_a_change() {
        let d = FileDiff::compute(Arc::from("a\nb\n"), Arc::from("a\nb"));
        assert_eq!((d.added, d.deleted), (1, 1));
        assert!(d.new.missing_newline(1));
    }

    // 11. A 20k-row diff renders a window without materialising rows.
    #[test]
    fn rows_iterator_is_windowed_over_a_20k_row_file() {
        let big: String = (0..20_000).map(|i| format!("row {i}\n")).collect();
        let mut d = Document::new(vec![entry("big.txt")]);
        d.sections[0].set_diff(Arc::new(FileDiff::compute(Arc::from(""), Arc::from(big))));
        d.reindex();
        assert_eq!(d.total(), 20_001);
        assert!(
            d.sections[0].segments() <= 3,
            "a 20k-row add is one segment"
        );
        let before = d.built.get();
        let rows: Vec<DocRow> = d.rows(10_000, 40).collect();
        assert_eq!(rows.len(), 40);
        assert_eq!(d.built.get() - before, 40, "only the window was produced");
        assert_eq!(
            rows[0].kind,
            RowKind::Line {
                tag: Tag::Add,
                run: 0,
                k: 9_999,
                old: None,
                new: Some(9_999)
            }
        );
    }

    // Phase 3: split layout pairs a change run's rows.
    #[test]
    fn split_pairs_three_removed_two_added_as_three_rows() {
        let mut s = loaded("f.txt", "a\nb\nc\nkeep\n", "A\nB\nkeep\n");
        assert_eq!(s.rows(), 1 + 5 + 1, "unified: header, 3 -, 2 +, keep");
        s.set_split(true);
        assert_eq!(s.rows(), 1 + 3 + 1, "split: header, 3 pairs, keep");
        let pair = |k: u32, o: Option<u32>, n: Option<u32>| RowKind::Pair {
            run: 0,
            k,
            old: o,
            new: n,
        };
        assert_eq!(s.row(0), RowKind::Header);
        assert_eq!(s.row(1), pair(0, Some(0), Some(0)), "(a, A)");
        assert_eq!(s.row(2), pair(1, Some(1), Some(1)), "(b, B)");
        assert_eq!(s.row(3), pair(2, Some(2), None), "(c, _)");
        // The pairing is the word-highlight pairing.
        for k in 0..3 {
            let RowKind::Pair { old, new, .. } = s.row(1 + k) else {
                panic!()
            };
            assert_eq!(old.is_some() && new.is_some(), is_paired(3, 2, k));
        }
        assert_eq!(
            s.row(4),
            RowKind::Line {
                tag: Tag::Ctx,
                run: 1,
                k: 0,
                old: Some(3),
                new: Some(2)
            }
        );
        s.set_split(false);
        assert_eq!(s.rows(), 7, "back to unified");
    }

    #[test]
    fn local_of_maps_rows_between_layouts() {
        let mut s = loaded("f.txt", &numbered(60, &[]), &numbered(60, &[30]));
        let unified: Vec<RowKind> = (0..s.rows()).map(|l| s.row(l)).collect();
        s.set_split(true);
        for k in &unified {
            let l = s.local_of(*k).expect("every unified row has a split row");
            match (*k, s.row(l)) {
                (
                    RowKind::Line {
                        tag: Tag::Del, old, ..
                    },
                    RowKind::Pair { old: o, .. },
                ) => {
                    assert_eq!(old, o)
                }
                (
                    RowKind::Line {
                        tag: Tag::Add, new, ..
                    },
                    RowKind::Pair { new: n, .. },
                ) => {
                    assert_eq!(new, n)
                }
                (a, b) => assert_eq!(a, b),
            }
        }
        let split: Vec<RowKind> = (0..s.rows()).map(|l| s.row(l)).collect();
        s.set_split(false);
        for k in split {
            let l = s.local_of(k).unwrap();
            if let RowKind::Pair { old, .. } = k {
                assert!(
                    matches!(s.row(l), RowKind::Line { tag: Tag::Del, old: o, .. } if o == old)
                );
            } else {
                assert_eq!(s.row(l), k);
            }
        }
    }

    #[test]
    fn split_rows_iterator_is_windowed_over_a_20k_row_file() {
        let new: String = (0..20_000).map(|i| format!("row {i}\n")).collect();
        let mut d = Document::new(vec![entry("big.txt")]);
        d.sections[0].set_diff(Arc::new(FileDiff::compute(Arc::from(""), Arc::from(new))));
        d.set_split(true);
        assert_eq!(d.total(), 1 + 20_000);
        assert!(d.sections[0].segments() <= 3);
        let before = d.built.get();
        let rows: Vec<DocRow> = d.rows(10_000, 40).collect();
        assert_eq!(rows.len(), 40);
        assert_eq!(d.built.get() - before, 40, "only the window was produced");
        assert!(matches!(
            rows[0].kind,
            RowKind::Pair {
                old: None,
                new: Some(9_999),
                ..
            }
        ));
    }

    #[test]
    fn lru_evicts_the_oldest() {
        let mut l: Lru<u32, u32> = Lru::new(2);
        l.put(1, 1);
        l.put(2, 2);
        assert_eq!(l.get(&1), Some(1));
        l.put(3, 3);
        assert_eq!(l.get(&2), None);
        assert_eq!(l.len(), 2);
    }
}
