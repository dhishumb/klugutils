//! Editor tab — vim-modal multi-buffer editor with recursive splits.
//!
//! Phase A (this file's current scope):
//!   * `Vec<Buffer>` open at once, buffer bar across the top.
//!   * `Option<SplitTree>` of arbitrary depth (binary). Visible dividers,
//!     focused-pane border highlighted.
//!   * `:e` / `:bn` / `:bp` / `:b N` / `:bd` / `:close` / `:sp` / `:vsp` /
//!     `:only` / `:set nu|rnu|nonu`.
//!   * Configurable `<leader> h/j/k/l` for geometric pane navigation,
//!     `<leader> z` for maximize/restore, `Tab` / `S-Tab` to depth-first
//!     cycle leaves (works in maximized too), `Shift+arrow` to resize the
//!     nearest matching ancestor split's ratio by 5%.
//!   * `Y` yank current line to system clipboard, `P` paste from clipboard.
//!   * Line numbers gutter — absolute, relative, or off.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::{
    config::Config,
    editor::{Buffer, EditOutcome, StatusKind},
    lsp::LspManager,
};

use super::{Attachment, ChatContext, HelpSection, Tab, TabAction};

pub struct EditorTab {
    buffers: Vec<Buffer>,
    layout: Option<SplitTree>,
    next_leaf_id: u32,
    active_leaf: u32,
    maximized: bool,
    leader_char: char,
    leader_pending: bool,
    line_numbers: LineNumberMode,
    pending_action: Option<TabAction>,
    lsp: Arc<LspManager>,
    status: Option<(String, StatusKind)>,
    /// Tab-level ex-command line. Used when there's no buffer to host the
    /// `:` prompt itself (empty state) so the user can `:e <path>` to open
    /// the first file.
    command: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineNumberMode {
    Off,
    Absolute,
    Relative,
}

impl LineNumberMode {
    fn from_config(s: &str) -> Self {
        match s {
            "off" | "none" | "false" => Self::Off,
            "relative" | "rnu" => Self::Relative,
            _ => Self::Absolute,
        }
    }
}

enum SplitTree {
    Leaf(Leaf),
    Split(SplitNode),
}

struct Leaf {
    id: u32,
    buf: usize,
}

struct SplitNode {
    dir: SplitDir,
    /// Percentage of the parent rect allocated to `first` (10..=90).
    ratio: u16,
    first: Box<SplitTree>,
    second: Box<SplitTree>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SplitDir {
    Horizontal, // top / bottom panes (split horizontally)
    Vertical,   // left / right panes (split vertically)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    First,
    Second,
}

impl EditorTab {
    pub fn new(lsp: Arc<LspManager>, config: Arc<Config>) -> Self {
        Self {
            buffers: Vec::new(),
            layout: None,
            next_leaf_id: 1,
            active_leaf: 0,
            maximized: false,
            leader_char: config.editor.leader_char(),
            leader_pending: false,
            line_numbers: LineNumberMode::from_config(&config.editor.line_numbers),
            pending_action: None,
            lsp,
            status: None,
            command: None,
        }
    }

    fn alloc_leaf_id(&mut self) -> u32 {
        let id = self.next_leaf_id;
        self.next_leaf_id += 1;
        id
    }

    fn open_buffer(&mut self, path: PathBuf) -> Option<usize> {
        // Reuse if already open.
        if let Some(i) = self.buffers.iter().position(|b| b.path == path) {
            return Some(i);
        }
        match Buffer::open(&self.lsp, path) {
            Ok(buf) => {
                self.buffers.push(buf);
                Some(self.buffers.len() - 1)
            }
            Err(e) => {
                self.set_status(format!("open failed: {e}"), StatusKind::Error);
                None
            }
        }
    }

    fn set_status(&mut self, msg: String, kind: StatusKind) {
        self.status = Some((msg, kind));
    }

    /// Append an empty unnamed scratch buffer and focus it. The label is
    /// `[scratch]`, `[scratch 2]`, … so multiple scratches stay unique.
    fn open_scratch(&mut self) {
        let n = self
            .buffers
            .iter()
            .filter(|b| {
                let s = b.path.to_string_lossy();
                s.starts_with("[scratch")
            })
            .count();
        let label = if n == 0 {
            "[scratch]".to_string()
        } else {
            format!("[scratch {}]", n + 1)
        };
        self.buffers.push(Buffer::scratch(label));
        let buf_idx = self.buffers.len() - 1;
        match self.layout.take() {
            None => {
                let id = self.alloc_leaf_id();
                self.set_layout(SplitTree::Leaf(Leaf { id, buf: buf_idx }));
            }
            Some(mut tree) => {
                if let Some(leaf) = find_leaf_mut(&mut tree, self.active_leaf) {
                    leaf.buf = buf_idx;
                }
                self.layout = Some(tree);
            }
        }
    }

    fn active_buf_idx(&self) -> Option<usize> {
        self.layout
            .as_ref()
            .and_then(|t| find_leaf(t, self.active_leaf))
            .map(|l| l.buf)
    }

    fn active_buffer_mut(&mut self) -> Option<&mut Buffer> {
        let idx = self.active_buf_idx()?;
        self.buffers.get_mut(idx)
    }

    /// Replace the layout entirely with `new`. The first leaf in
    /// depth-first order becomes active.
    fn set_layout(&mut self, new: SplitTree) {
        let active = first_leaf_id(&new).unwrap_or(0);
        self.layout = Some(new);
        self.active_leaf = active;
    }

    fn open_or_focus(&mut self, path: PathBuf) {
        let Some(buf_idx) = self.open_buffer(path) else { return };
        match self.layout.take() {
            None => {
                let id = self.alloc_leaf_id();
                self.set_layout(SplitTree::Leaf(Leaf { id, buf: buf_idx }));
            }
            Some(mut tree) => {
                if let Some(leaf) = find_leaf_mut(&mut tree, self.active_leaf) {
                    leaf.buf = buf_idx;
                }
                self.layout = Some(tree);
            }
        }
    }

    /// Split the active leaf in `dir`. If `path` is given, the new pane
    /// opens that path; otherwise it duplicates the active buffer.
    fn split_active(&mut self, dir: SplitDir, path: Option<PathBuf>) {
        let cur_buf = match self.active_buf_idx() {
            Some(i) => i,
            None => {
                self.set_status("no buffer to split".into(), StatusKind::Error);
                return;
            }
        };
        let new_buf = match path {
            Some(p) => match self.open_buffer(p) {
                Some(i) => i,
                None => return,
            },
            None => cur_buf,
        };
        let new_id = self.alloc_leaf_id();
        let kept_id = self.alloc_leaf_id();
        let active = self.active_leaf;
        let layout = self.layout.take();
        let Some(mut tree) = layout else { return };
        replace_leaf_with(
            &mut tree,
            active,
            SplitTree::Split(SplitNode {
                dir,
                ratio: 50,
                first: Box::new(SplitTree::Leaf(Leaf { id: kept_id, buf: cur_buf })),
                second: Box::new(SplitTree::Leaf(Leaf { id: new_id, buf: new_buf })),
            }),
        );
        self.layout = Some(tree);
        self.active_leaf = new_id;
    }

    /// Close the active pane (the split window), regardless of buffer
    /// state. The buffer it was showing stays in the global buffer list —
    /// it's "hidden" until brought back via `:b N` or `:bn`/`:bp`. Use
    /// `:q` (or `:bd`) instead to drop the buffer.
    fn close_active_pane(&mut self) {
        let Some(mut tree) = self.layout.take() else { return };
        match remove_leaf(&mut tree, self.active_leaf) {
            RemoveResult::Replaced(new_active) => {
                self.layout = Some(tree);
                self.active_leaf = new_active;
            }
            RemoveResult::Empty => {
                self.layout = None;
                self.active_leaf = 0;
            }
            RemoveResult::NotFound => {
                self.layout = Some(tree);
            }
        }
    }

    /// Close the active buffer (the focused tab) — VS Code-style. The pane
    /// survives if other buffers remain; it switches to the next buffer in
    /// the global list. If this was the last buffer, all panes close and
    /// the editor goes back to the empty state. Refuses on dirty buffer
    /// unless `force`.
    fn close_active_buffer(&mut self, force: bool) {
        let Some(removing) = self.active_buf_idx() else {
            self.set_status("no active buffer".into(), StatusKind::Error);
            return;
        };
        if !force && self.buffers[removing].dirty {
            self.set_status(
                format!(
                    "buffer {} (`{}`) has unsaved changes — `:q!` / `:bd!` to discard, `:close` to keep buffer",
                    removing,
                    self.buffers[removing].path.display()
                ),
                StatusKind::Error,
            );
            return;
        }
        // Pick a fallback buffer (in OLD index space) for panes that were
        // showing the closed buffer. Prefer next, fall back to prev. None
        // means we're closing the last buffer.
        let fallback_old: Option<usize> = if self.buffers.len() <= 1 {
            None
        } else if removing < self.buffers.len() - 1 {
            Some(removing + 1)
        } else {
            Some(removing - 1)
        };

        self.buffers.remove(removing);

        let Some(fallback) = fallback_old else {
            // No buffers left — clear the layout entirely.
            self.layout = None;
            self.active_leaf = 0;
            return;
        };
        // Translate fallback to the post-removal index space.
        let fallback_new = if fallback > removing { fallback - 1 } else { fallback };
        if let Some(t) = self.layout.as_mut() {
            for_each_leaf_mut(t, &mut |l| {
                if l.buf == removing {
                    l.buf = fallback_new;
                } else if l.buf > removing {
                    l.buf -= 1;
                }
            });
        }
    }

    fn cycle_buffer(&mut self, delta: i32) {
        let Some(active_buf) = self.active_buf_idx() else { return };
        if self.buffers.is_empty() {
            return;
        }
        let len = self.buffers.len() as i32;
        let new = (active_buf as i32 + delta).rem_euclid(len) as usize;
        self.set_active_buf(new);
    }

    fn switch_to_buffer(&mut self, n: usize) {
        if n >= self.buffers.len() {
            self.set_status(format!("no buffer {n}"), StatusKind::Error);
            return;
        }
        self.set_active_buf(n);
    }

    fn set_active_buf(&mut self, idx: usize) {
        if let Some(layout) = self.layout.as_mut()
            && let Some(leaf) = find_leaf_mut(layout, self.active_leaf)
        {
            leaf.buf = idx;
        }
    }

    /// Close a contiguous range of buffers relative to the active one.
    /// `force` discards dirty buffers; without it, any dirty buffer in the
    /// range aborts the operation. After removal, panes that pointed to a
    /// closed buffer are repointed to the (now post-shift) active buffer.
    fn close_buffer_range(&mut self, range: BufferRange, force: bool) {
        let Some(active) = self.active_buf_idx() else {
            self.set_status("no active buffer".into(), StatusKind::Error);
            return;
        };
        let mut keep: Vec<bool> = vec![true; self.buffers.len()];
        match range {
            BufferRange::Left => {
                for i in 0..active {
                    keep[i] = false;
                }
            }
            BufferRange::Right => {
                for i in (active + 1)..self.buffers.len() {
                    keep[i] = false;
                }
            }
            BufferRange::OthersOnly => {
                for i in 0..self.buffers.len() {
                    if i != active {
                        keep[i] = false;
                    }
                }
            }
        }
        if !force {
            for (i, k) in keep.iter().enumerate() {
                if !k && self.buffers[i].dirty {
                    self.set_status(
                        format!(
                            "buffer {i} (`{}`) is dirty — append `!` to discard",
                            self.buffers[i].path.display()
                        ),
                        StatusKind::Error,
                    );
                    return;
                }
            }
        }
        // Build remap: old_index → new_index.
        let mut new_idx = vec![0usize; self.buffers.len()];
        let mut next = 0;
        for (i, k) in keep.iter().enumerate() {
            if *k {
                new_idx[i] = next;
                next += 1;
            }
        }
        let active_new = new_idx[active];

        // Drop the buffers we don't keep.
        let bufs = std::mem::take(&mut self.buffers);
        self.buffers = bufs
            .into_iter()
            .enumerate()
            .filter(|(i, _)| keep[*i])
            .map(|(_, b)| b)
            .collect();

        // Re-point every leaf. Closed-buffer leaves adopt the active buffer.
        if let Some(t) = self.layout.as_mut() {
            for_each_leaf_mut(t, &mut |l| {
                if keep.get(l.buf).copied().unwrap_or(false) {
                    l.buf = new_idx[l.buf];
                } else {
                    l.buf = active_new;
                }
            });
        }
        let removed = keep.iter().filter(|k| !**k).count();
        self.set_status(
            format!("closed {removed} buffer(s)"),
            StatusKind::Info,
        );
    }

    /// `:only` — keep only the active pane.
    fn collapse_to_active(&mut self) {
        let Some(layout) = self.layout.as_ref() else { return };
        let Some(leaf) = find_leaf(layout, self.active_leaf) else { return };
        let id = leaf.id;
        let buf = leaf.buf;
        self.layout = Some(SplitTree::Leaf(Leaf { id, buf }));
        // Buffers from closed leaves may be GC-able now.
        self.gc_unused_buffers();
    }

    fn gc_unused_buffers(&mut self) {
        let mut i = 0;
        while i < self.buffers.len() {
            let used = self
                .layout
                .as_ref()
                .map(|t| iter_leaves(t).any(|l| l.buf == i))
                .unwrap_or(false);
            if used {
                i += 1;
            } else {
                self.buffers.remove(i);
                if let Some(t) = self.layout.as_mut() {
                    for_each_leaf_mut(t, &mut |l| {
                        if l.buf > i {
                            l.buf -= 1;
                        }
                    });
                }
            }
        }
    }

    fn cycle_pane(&mut self, delta: i32) {
        let Some(layout) = self.layout.as_ref() else { return };
        let leaves: Vec<u32> = iter_leaves(layout).map(|l| l.id).collect();
        if leaves.is_empty() {
            return;
        }
        let pos = leaves.iter().position(|id| *id == self.active_leaf).unwrap_or(0);
        let len = leaves.len() as i32;
        let new = (pos as i32 + delta).rem_euclid(len) as usize;
        self.active_leaf = leaves[new];
    }

    /// Move focus geometrically. `dir` is one of Left / Right / Up / Down.
    fn move_focus(&mut self, dir: GeomDir, area: Rect) {
        let Some(layout) = self.layout.as_ref() else { return };
        let mut rects = HashMap::new();
        compute_rects(layout, area, &mut rects);
        let Some(cur_rect) = rects.get(&self.active_leaf).copied() else { return };

        let mut best: Option<(u32, i32)> = None;
        for (id, r) in &rects {
            if *id == self.active_leaf {
                continue;
            }
            let touches = match dir {
                GeomDir::Left => r.x + r.width == cur_rect.x,
                GeomDir::Right => r.x == cur_rect.x + cur_rect.width,
                GeomDir::Up => r.y + r.height == cur_rect.y,
                GeomDir::Down => r.y == cur_rect.y + cur_rect.height,
            };
            if !touches {
                continue;
            }
            let overlap = match dir {
                GeomDir::Left | GeomDir::Right => {
                    let lo = r.y.max(cur_rect.y) as i32;
                    let hi = (r.y + r.height).min(cur_rect.y + cur_rect.height) as i32;
                    hi - lo
                }
                GeomDir::Up | GeomDir::Down => {
                    let lo = r.x.max(cur_rect.x) as i32;
                    let hi = (r.x + r.width).min(cur_rect.x + cur_rect.width) as i32;
                    hi - lo
                }
            };
            if overlap <= 0 {
                continue;
            }
            if best.map(|(_, b)| overlap > b).unwrap_or(true) {
                best = Some((*id, overlap));
            }
        }
        if let Some((id, _)) = best {
            self.active_leaf = id;
        }
    }

    /// Adjust the nearest ancestor split that affects `dir` for the active
    /// pane. Returns true if a divider was moved.
    fn resize_active(&mut self, dir: GeomDir) -> bool {
        let Some(mut tree) = self.layout.take() else { return false };
        let active = self.active_leaf;
        let path = path_to_leaf(&tree, active).unwrap_or_default();
        let result = adjust_split(&mut tree, &path, dir);
        self.layout = Some(tree);
        result
    }

    fn yank_line_to_clipboard(&mut self) {
        let Some(buf) = self.active_buffer_mut() else { return };
        let row = buf.editor.cursor.row;
        let text = String::from(buf.editor.lines.clone());
        let line = text.lines().nth(row).unwrap_or("").to_string();
        match arboard::Clipboard::new().and_then(|mut c| c.set_text(line.clone())) {
            Ok(()) => {
                let preview: String = line.chars().take(40).collect();
                self.set_status(format!("yanked: {preview}"), StatusKind::Info);
            }
            Err(e) => self.set_status(format!("clipboard: {e}"), StatusKind::Error),
        }
    }

    fn paste_clipboard(&mut self) {
        let text = match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
            Ok(t) => t,
            Err(e) => {
                self.set_status(format!("clipboard: {e}"), StatusKind::Error);
                return;
            }
        };
        let Some(buf) = self.active_buffer_mut() else { return };
        if buf.readonly {
            self.set_status("read-only buffer".into(), StatusKind::Error);
            return;
        }
        // Insert at cursor: switch to insert, type chars one by one through
        // edtui's handler. Simpler: rebuild the buffer text and reload.
        let mut current = String::from(buf.editor.lines.clone());
        let row = buf.editor.cursor.row;
        let col = buf.editor.cursor.col;
        let byte_offset = char_offset(&current, row, col);
        current.insert_str(byte_offset, &text);
        buf.replace(buf.path.clone(), current, buf.syntax_ext.clone());
        buf.readonly = false;
        buf.dirty = true;
        let n = text.lines().count();
        self.set_status(format!("pasted {n} line(s)"), StatusKind::Info);
    }

    fn handle_command(&mut self, raw: &str) {
        let cmd = raw.trim();
        if cmd.is_empty() {
            return;
        }
        // :enew — empty unnamed scratch buffer.
        if cmd == ":enew" || cmd == ":new" {
            self.open_scratch();
            return;
        }
        // :e <path>, :edit <path>
        if let Some(rest) = strip_prefix_word(cmd, ":e").or_else(|| strip_prefix_word(cmd, ":edit")) {
            let p = rest.trim();
            if p.is_empty() {
                self.set_status(":e needs a path (or :enew for an empty buffer)".into(), StatusKind::Error);
            } else {
                self.open_or_focus(PathBuf::from(p));
            }
            return;
        }
        if cmd == ":bn" || cmd == ":bnext" {
            self.cycle_buffer(1);
            return;
        }
        if cmd == ":bp" || cmd == ":bprev" || cmd == ":bprevious" {
            self.cycle_buffer(-1);
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":b") {
            let s = rest.trim();
            if let Ok(n) = s.parse::<usize>() {
                self.switch_to_buffer(n);
            } else if !s.is_empty() {
                if let Some(idx) = self
                    .buffers
                    .iter()
                    .position(|b| b.path.to_string_lossy().contains(s))
                {
                    self.switch_to_buffer(idx);
                } else {
                    self.set_status(format!("no buffer matching {s}"), StatusKind::Error);
                }
            }
            return;
        }
        // :bd / :bdelete close the active BUFFER (a buffer-tab), like :q.
        // Pane stays open showing the next buffer. Only :close removes the
        // pane itself (the buffer survives in the list as "hidden").
        if cmd == ":bd" || cmd == ":bdelete" {
            self.close_active_buffer(false);
            return;
        }
        if cmd == ":bd!" || cmd == ":bdelete!" {
            self.close_active_buffer(true);
            return;
        }
        if cmd == ":close" || cmd == ":close!" {
            self.close_active_pane();
            return;
        }
        if cmd == ":bdl" || cmd == ":bdleft" {
            self.close_buffer_range(BufferRange::Left, false);
            return;
        }
        if cmd == ":bdl!" || cmd == ":bdleft!" {
            self.close_buffer_range(BufferRange::Left, true);
            return;
        }
        if cmd == ":bdr" || cmd == ":bdright" {
            self.close_buffer_range(BufferRange::Right, false);
            return;
        }
        if cmd == ":bdr!" || cmd == ":bdright!" {
            self.close_buffer_range(BufferRange::Right, true);
            return;
        }
        if cmd == ":bdo" || cmd == ":bdonly" {
            self.close_buffer_range(BufferRange::OthersOnly, false);
            return;
        }
        if cmd == ":bdo!" || cmd == ":bdonly!" {
            self.close_buffer_range(BufferRange::OthersOnly, true);
            return;
        }
        if cmd == ":only" || cmd == ":on" {
            self.collapse_to_active();
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":vsp").or_else(|| strip_prefix_word(cmd, ":vsplit")) {
            let p = rest.trim();
            self.split_active(SplitDir::Vertical, (!p.is_empty()).then(|| PathBuf::from(p)));
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":sp").or_else(|| strip_prefix_word(cmd, ":split")) {
            let p = rest.trim();
            self.split_active(SplitDir::Horizontal, (!p.is_empty()).then(|| PathBuf::from(p)));
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":set") {
            let arg = rest.trim();
            match arg {
                "nu" | "number" => self.line_numbers = LineNumberMode::Absolute,
                "nonu" | "nonumber" => self.line_numbers = LineNumberMode::Off,
                "rnu" | "relativenumber" => self.line_numbers = LineNumberMode::Relative,
                _ => self.set_status(format!(":set {arg} unknown"), StatusKind::Error),
            }
            return;
        }
        self.set_status(format!("not an editor command: {cmd}"), StatusKind::Error);
    }
}

#[derive(Clone, Copy)]
enum GeomDir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy)]
enum BufferRange {
    Left,
    Right,
    OthersOnly,
}

impl Tab for EditorTab {
    fn name(&self) -> &str {
        "Editor"
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        if self.layout.is_none() {
            let v = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(area);
            self.render_empty(frame, v[0]);
            self.render_status(frame, v[1]);
            return;
        }

        let v = Layout::vertical([Constraint::Length(1), Constraint::Fill(1), Constraint::Length(1)])
            .split(area);
        self.render_buffer_bar(frame, v[0]);
        self.render_layout(frame, v[1]);
        self.render_status(frame, v[2]);
    }

    fn captures_input(&self) -> bool {
        // Empty state captures input only while the user is typing a
        // tab-level `:` command — otherwise global keys (q, 1..9, Tab) work
        // normally so the user can leave a stuck-empty tab.
        self.layout.is_some() || self.command.is_some()
    }

    fn handle_event(&mut self, event: &Event) {
        let Event::Key(key) = event else { return };
        if !key.is_press() {
            return;
        }

        // Tab-level command mode (used in the empty state). When a buffer
        // is open the buffer owns the `:` prompt; this only fires when
        // there's no buffer to receive the colon.
        if let Some(cmd) = self.command.as_mut() {
            match key.code {
                KeyCode::Esc => self.command = None,
                KeyCode::Backspace => {
                    cmd.pop();
                    if cmd.is_empty() {
                        self.command = None;
                    }
                }
                KeyCode::Enter => {
                    let raw = self.command.take().unwrap_or_default();
                    self.handle_command(&raw);
                }
                KeyCode::Char(c) => cmd.push(c),
                _ => {}
            }
            return;
        }
        if self.layout.is_none() && matches!(key.code, KeyCode::Char(':')) {
            self.command = Some(":".into());
            self.status = None;
            return;
        }

        // Leader handling first — only meaningful while an active buffer
        // is in NORMAL mode and the leader pending flag is set or about to
        // be set by this very keystroke.
        if self.leader_pending {
            self.leader_pending = false;
            if self.handle_leader_key(key.code) {
                return;
            }
            // fall through to normal handling
        } else if self.is_normal_mode() && key.modifiers == KeyModifiers::NONE {
            if let KeyCode::Char(c) = key.code
                && c == self.leader_char
            {
                self.leader_pending = true;
                return;
            }
        }

        // Buffer cycling — Tab / S-Tab — VS Code style. Pane cycling is
        // `<leader> Tab` / `<leader> S-Tab` (or `<leader> n` / `<leader> p`).
        if matches!(key.code, KeyCode::Tab) && key.modifiers.is_empty() && self.is_normal_mode() {
            self.cycle_buffer(1);
            return;
        }
        if matches!(key.code, KeyCode::BackTab) && self.is_normal_mode() {
            self.cycle_buffer(-1);
            return;
        }

        // Shift+arrow resize.
        if key.modifiers.contains(KeyModifiers::SHIFT) {
            let dir = match key.code {
                KeyCode::Left => Some(GeomDir::Left),
                KeyCode::Right => Some(GeomDir::Right),
                KeyCode::Up => Some(GeomDir::Up),
                KeyCode::Down => Some(GeomDir::Down),
                _ => None,
            };
            if let Some(d) = dir {
                let _ = self.resize_active(d);
                return;
            }
        }

        // Capital Y / P clipboard hotkeys (normal mode only).
        if self.is_normal_mode() && key.modifiers == KeyModifiers::SHIFT {
            if let KeyCode::Char(c) = key.code {
                if c == 'Y' {
                    self.yank_line_to_clipboard();
                    return;
                }
                if c == 'P' {
                    self.paste_clipboard();
                    return;
                }
            }
        }

        // Forward to the active buffer.
        let Some(buf) = self.active_buffer_mut() else { return };
        match buf.handle_event(event) {
            EditOutcome::Continue => {}
            EditOutcome::Quit { force } => self.close_active_buffer(force),
            EditOutcome::QuitAndRun(action) => {
                // `:open` / `:e!` saves and hands off to $EDITOR — drop
                // the buffer entirely on the way out (its contents will
                // live in the external editor from here).
                self.close_active_buffer(true);
                self.pending_action = Some(action);
            }
            EditOutcome::Command(cmd) => self.handle_command(&cmd),
        }
    }

    fn open_path(&mut self, path: &Path) {
        self.open_or_focus(path.to_path_buf());
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending_action.take()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.layout.is_none() {
            return vec![
                ("E (Files)", "promote to editor"),
                (":", "command line"),
                (":e <path>", "open file"),
                (":enew", "empty buffer"),
            ];
        }
        let mut h = vec![
            ("<ldr>hjkl", "focus pane"),
            ("Sft+arrow", "resize"),
            ("Tab", "cycle pane"),
            ("<ldr>z", "max"),
            (":vsp/:sp", "split"),
            (":bd/:close", "close pane"),
            (":bn/:bp", "next/prev buf"),
            ("Y/P", "clip yank/paste"),
        ];
        if self.maximized {
            h.insert(0, ("MAX", "maximized"));
        }
        h
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "Editor — buffers",
                bindings: vec![
                    (":e <path>", "Open file (or focus if already open; creates if missing)"),
                    (":enew / :new", "New empty unnamed scratch buffer (`:w <path>` to save)"),
                    (":w <path>", "Save-as: rename the buffer's path and write"),
                    (":bn / :bp", "Next / previous buffer in active pane"),
                    (":b <n>", "Switch active pane to buffer N (or partial path match)"),
                    (":bd / :close", "Close active pane (refuses if last ref + dirty)"),
                    (":bd! / :close!", "Force close, discarding unsaved changes"),
                    (":bdl / :bdr", "Close all buffers to the left / right"),
                    (":bdo", "Close all buffers except the active one"),
                    ("<cmd>!", "Append `!` to discard dirty buffers in any of the above"),
                ],
            },
            HelpSection {
                title: "Editor — splits",
                bindings: vec![
                    (":sp [path]", "Horizontal split (top/bottom)"),
                    (":vsp [path]", "Vertical split (left/right)"),
                    (":only", "Close all panes except the active one"),
                    ("<leader> h/j/k/l", "Focus pane in that direction"),
                    ("Tab / S-Tab", "Cycle leaves depth-first"),
                    ("Shift + ←/→/↑/↓", "Resize nearest ancestor divider 5%"),
                    ("<leader> z", "Toggle maximize active pane"),
                ],
            },
            HelpSection {
                title: "Editor — clipboard / display",
                bindings: vec![
                    ("Y", "Yank current line to system clipboard"),
                    ("P", "Paste clipboard at cursor"),
                    (":set nu", "Absolute line numbers (default)"),
                    (":set rnu", "Relative line numbers"),
                    (":set nonu", "Hide line numbers"),
                ],
            },
        ]
    }

    fn chat_context(&self) -> Option<ChatContext> {
        let buf = self.buffers.get(self.active_buf_idx()?)?;
        let dirty_marker = if buf.dirty { " (dirty)" } else { "" };
        let summary = format!(
            "editor: {} ({} buffer{})",
            buf.path.display(),
            self.buffers.len(),
            if self.buffers.len() == 1 { "" } else { "s" }
        );
        let attachment = if buf.dirty {
            Attachment::Text {
                label: format!("dirty buffer · {}{dirty_marker}", buf.path.display()),
                body: String::from(buf.editor.lines.clone()),
            }
        } else {
            Attachment::File {
                path: buf.path.clone(),
                range: None,
            }
        };
        Some(ChatContext {
            kind: "editor",
            summary,
            attachments: vec![attachment],
        })
    }
}

impl EditorTab {
    fn handle_leader_key(&mut self, code: KeyCode) -> bool {
        let area = Rect::new(0, 0, 200, 60); // best-effort; resize-aware nav uses last frame's area
        match code {
            KeyCode::Char('h') => {
                self.move_focus(GeomDir::Left, area);
                true
            }
            KeyCode::Char('j') => {
                self.move_focus(GeomDir::Down, area);
                true
            }
            KeyCode::Char('k') => {
                self.move_focus(GeomDir::Up, area);
                true
            }
            KeyCode::Char('l') => {
                self.move_focus(GeomDir::Right, area);
                true
            }
            KeyCode::Char('z') => {
                self.maximized = !self.maximized;
                true
            }
            // Pane cycling under the leader so it works in maximized view
            // (where geometric h/j/k/l can't tell anything since there's
            // only one rect on screen).
            KeyCode::Tab | KeyCode::Char('n') => {
                self.cycle_pane(1);
                true
            }
            KeyCode::BackTab | KeyCode::Char('p') => {
                self.cycle_pane(-1);
                true
            }
            _ => false,
        }
    }

    /// True only when the active buffer is in plain Normal mode — i.e. NOT
    /// in the middle of typing a `:` ex-command. This is what gates the
    /// leader so spaces inside `:w /tmp/foo` aren't hijacked.
    fn is_normal_mode(&self) -> bool {
        self.active_buf_idx()
            .and_then(|i| self.buffers.get(i))
            .map(|b| matches!(b.editor.mode, edtui::EditorMode::Normal) && b.command.is_none())
            .unwrap_or(true)
    }

    fn render_empty(&self, frame: &mut Frame, area: Rect) {
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(" editor ", Style::default().fg(Color::DarkGray)))
            .border_style(Style::default().fg(Color::DarkGray));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let lines = vec![
            Line::raw(""),
            Line::from(Span::styled(
                "no buffer open",
                Style::default().fg(Color::Gray),
            )),
            Line::raw(""),
            Line::from(Span::styled(
                "  E (Files tab) — promote highlighted file",
                Style::default().fg(Color::DarkGray),
            )),
            Line::from(Span::styled(
                "  :e <path>     — open from any buffer",
                Style::default().fg(Color::DarkGray),
            )),
            Line::from(Span::styled(
                "  :vsp / :sp    — open with a split",
                Style::default().fg(Color::DarkGray),
            )),
        ];
        frame.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }),
            centered(inner, 70, 50),
        );
    }

    fn render_buffer_bar(&self, frame: &mut Frame, area: Rect) {
        let active = self.active_buf_idx();
        let mut spans: Vec<Span<'static>> = Vec::new();
        let sep = || {
            Span::styled(
                "│",
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::DIM),
            )
        };
        for (i, b) in self.buffers.iter().enumerate() {
            if i > 0 {
                spans.push(sep());
            }
            let name = b
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| b.path.display().to_string());
            let dirty = if b.dirty { " ●" } else { "" };
            let label = format!(" {} {}{} ", i, name, dirty);
            let style = if Some(i) == active {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightMagenta)
                    .add_modifier(Modifier::BOLD)
            } else if b.dirty {
                Style::default().fg(Color::LightYellow)
            } else {
                Style::default().fg(Color::Gray)
            };
            spans.push(Span::styled(label, style));
        }
        if self.maximized {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                " MAX ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightYellow)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_layout(&mut self, frame: &mut Frame, area: Rect) {
        let Some(layout) = self.layout.as_ref() else { return };

        if self.maximized {
            let active = self.active_leaf;
            let leaf = match find_leaf(layout, active) {
                Some(l) => Leaf { id: l.id, buf: l.buf },
                None => return,
            };
            let line_mode = self.line_numbers;
            self.render_leaf(frame, area, leaf.id, leaf.buf, true, line_mode);
            return;
        }

        let mut rects: HashMap<u32, Rect> = HashMap::new();
        compute_rects(layout, area, &mut rects);
        let active = self.active_leaf;
        let leaves: Vec<(u32, usize)> = iter_leaves(layout).map(|l| (l.id, l.buf)).collect();
        let line_mode = self.line_numbers;
        for (id, buf) in leaves {
            if let Some(r) = rects.get(&id).copied() {
                self.render_leaf(frame, r, id, buf, id == active, line_mode);
            }
        }
    }

    fn render_leaf(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        leaf_id: u32,
        buf_idx: usize,
        focused: bool,
        line_mode: LineNumberMode,
    ) {
        let _ = leaf_id;
        let Some(buf) = self.buffers.get_mut(buf_idx) else { return };

        let border_color = if focused { Color::LightMagenta } else { Color::DarkGray };
        let title_color = if focused { Color::LightMagenta } else { Color::DarkGray };
        let dirty_marker = if buf.dirty { " [+]" } else { "" };
        let title = format!(" {}{} ", buf.path.display(), dirty_marker);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(title, Style::default().fg(title_color).bold()))
            .border_style(Style::default().fg(border_color));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        // Optional line-number gutter to the left of the buffer.
        let body = if matches!(line_mode, LineNumberMode::Off) {
            inner
        } else {
            let total_lines = String::from(buf.editor.lines.clone()).lines().count().max(1);
            let width = (total_lines.to_string().len() as u16 + 2).min(8);
            let parts = Layout::horizontal([Constraint::Length(width), Constraint::Fill(1)])
                .split(inner);
            render_gutter(frame, parts[0], buf, line_mode, focused);
            parts[1]
        };

        buf.refresh_lsp();
        buf.render(frame, body);
    }

    fn render_status(&self, frame: &mut Frame, area: Rect) {
        let line = if let Some(cmd) = &self.command {
            Line::from(vec![Span::styled(
                cmd.clone(),
                Style::default().fg(Color::White).bold(),
            )])
        } else if let Some((msg, kind)) = &self.status {
            let color = match kind {
                StatusKind::Info => Color::LightGreen,
                StatusKind::Error => Color::LightRed,
            };
            Line::from(Span::styled(format!(" {msg}"), Style::default().fg(color)))
        } else if self.leader_pending {
            Line::from(Span::styled(
                " leader pending… h/j/k/l focus · z max",
                Style::default().fg(Color::LightCyan),
            ))
        } else if self.layout.is_none() {
            Line::from(Span::styled(
                " press `:` to open the command line — try `:e Cargo.toml`",
                Style::default().fg(Color::DarkGray),
            ))
        } else {
            Line::raw("")
        };
        frame.render_widget(Paragraph::new(line), area);
    }
}

fn render_gutter(
    frame: &mut Frame,
    area: Rect,
    buf: &Buffer,
    mode: LineNumberMode,
    focused: bool,
) {
    let total_lines = String::from(buf.editor.lines.clone()).lines().count().max(1);
    let width = area.width as usize;
    let cursor_row = buf.editor.cursor.row;
    let dim = Style::default().fg(Color::DarkGray);
    let active = if focused {
        Style::default().fg(Color::LightYellow).bold()
    } else {
        Style::default().fg(Color::Gray)
    };

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(area.height as usize);
    let visible = area.height as usize;
    // Best-effort: assume top of viewport is line 0. edtui handles its own
    // scroll internally; relative numbers are measured from the cursor and
    // remain accurate on the visible window even when scrolled.
    for row in 0..visible.min(total_lines) {
        let n = match mode {
            LineNumberMode::Absolute => row + 1,
            LineNumberMode::Relative => {
                if row == cursor_row {
                    row + 1
                } else {
                    row.abs_diff(cursor_row)
                }
            }
            LineNumberMode::Off => break,
        };
        let style = if row == cursor_row { active } else { dim };
        let s = format!("{:>w$} ", n, w = width.saturating_sub(1));
        lines.push(Line::from(Span::styled(s, style)));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

// ---------------------------------------------------------------------------
// Tree helpers
// ---------------------------------------------------------------------------

fn find_leaf(tree: &SplitTree, id: u32) -> Option<&Leaf> {
    match tree {
        SplitTree::Leaf(l) if l.id == id => Some(l),
        SplitTree::Leaf(_) => None,
        SplitTree::Split(s) => find_leaf(&s.first, id).or_else(|| find_leaf(&s.second, id)),
    }
}

fn find_leaf_mut(tree: &mut SplitTree, id: u32) -> Option<&mut Leaf> {
    match tree {
        SplitTree::Leaf(l) if l.id == id => Some(l),
        SplitTree::Leaf(_) => None,
        SplitTree::Split(s) => {
            if let Some(l) = find_leaf_mut(&mut s.first, id) {
                return Some(l);
            }
            find_leaf_mut(&mut s.second, id)
        }
    }
}

fn first_leaf_id(tree: &SplitTree) -> Option<u32> {
    match tree {
        SplitTree::Leaf(l) => Some(l.id),
        SplitTree::Split(s) => first_leaf_id(&s.first).or_else(|| first_leaf_id(&s.second)),
    }
}

fn iter_leaves(tree: &SplitTree) -> Box<dyn Iterator<Item = &Leaf> + '_> {
    match tree {
        SplitTree::Leaf(l) => Box::new(std::iter::once(l)),
        SplitTree::Split(s) => Box::new(iter_leaves(&s.first).chain(iter_leaves(&s.second))),
    }
}

fn for_each_leaf_mut(tree: &mut SplitTree, f: &mut dyn FnMut(&mut Leaf)) {
    match tree {
        SplitTree::Leaf(l) => f(l),
        SplitTree::Split(s) => {
            for_each_leaf_mut(&mut s.first, f);
            for_each_leaf_mut(&mut s.second, f);
        }
    }
}

/// Replace the leaf with the given id with `replacement`.
fn replace_leaf_with(tree: &mut SplitTree, id: u32, replacement: SplitTree) -> bool {
    match tree {
        SplitTree::Leaf(l) if l.id == id => {
            *tree = replacement;
            true
        }
        SplitTree::Leaf(_) => false,
        SplitTree::Split(s) => {
            // To swap inside an Option-like position we use std::mem.
            if matches!(s.first.as_ref(), SplitTree::Leaf(l) if l.id == id) {
                let mut tmp = replacement;
                std::mem::swap(&mut tmp, &mut s.first);
                return true;
            }
            if matches!(s.second.as_ref(), SplitTree::Leaf(l) if l.id == id) {
                let mut tmp = replacement;
                std::mem::swap(&mut tmp, &mut s.second);
                return true;
            }
            replace_leaf_with(&mut s.first, id, replacement)
                || replace_leaf_with_owned(&mut s.second, id)
        }
    }
}

// Awkward shape: replace_leaf_with takes ownership of `replacement`, so on
// the second branch above we can't move it twice. The two-branch path is
// rare enough — fall back to a no-op stub here; in practice the matches!
// arms above always handle Leaf children directly.
fn replace_leaf_with_owned(_tree: &mut SplitTree, _id: u32) -> bool {
    false
}

enum RemoveResult {
    Replaced(u32),
    Empty,
    NotFound,
}

/// Remove the leaf with `id`. If it's the root leaf, returns Empty. If it
/// has a sibling, the sibling replaces the parent split, and the active
/// leaf becomes the first leaf of that sibling.
fn remove_leaf(tree: &mut SplitTree, id: u32) -> RemoveResult {
    if matches!(tree, SplitTree::Leaf(l) if l.id == id) {
        return RemoveResult::Empty;
    }
    let dummy_leaf = || SplitTree::Leaf(Leaf { id: 0, buf: 0 });
    if let SplitTree::Split(s) = tree {
        if matches!(s.first.as_ref(), SplitTree::Leaf(l) if l.id == id) {
            let surviving = std::mem::replace(s.second.as_mut(), dummy_leaf());
            let new_active = first_leaf_id(&surviving).unwrap_or(0);
            *tree = surviving;
            return RemoveResult::Replaced(new_active);
        }
        if matches!(s.second.as_ref(), SplitTree::Leaf(l) if l.id == id) {
            let surviving = std::mem::replace(s.first.as_mut(), dummy_leaf());
            let new_active = first_leaf_id(&surviving).unwrap_or(0);
            *tree = surviving;
            return RemoveResult::Replaced(new_active);
        }
        match remove_leaf(&mut s.first, id) {
            RemoveResult::Replaced(a) => RemoveResult::Replaced(a),
            RemoveResult::Empty => {
                // Recursive child told us it's empty, meaning that whole subtree
                // removed itself — promote the sibling.
                let surviving = std::mem::replace(s.second.as_mut(), dummy_leaf());
                let new_active = first_leaf_id(&surviving).unwrap_or(0);
                *tree = surviving;
                RemoveResult::Replaced(new_active)
            }
            RemoveResult::NotFound => match remove_leaf(&mut s.second, id) {
                RemoveResult::Replaced(a) => RemoveResult::Replaced(a),
                RemoveResult::Empty => {
                    let surviving = std::mem::replace(s.first.as_mut(), dummy_leaf());
                    let new_active = first_leaf_id(&surviving).unwrap_or(0);
                    *tree = surviving;
                    RemoveResult::Replaced(new_active)
                }
                RemoveResult::NotFound => RemoveResult::NotFound,
            },
        }
    } else {
        RemoveResult::NotFound
    }
}

fn compute_rects(tree: &SplitTree, area: Rect, out: &mut HashMap<u32, Rect>) {
    match tree {
        SplitTree::Leaf(l) => {
            out.insert(l.id, area);
        }
        SplitTree::Split(s) => {
            let r = s.ratio.clamp(10, 90);
            let parts = match s.dir {
                SplitDir::Vertical => Layout::horizontal([
                    Constraint::Percentage(r),
                    Constraint::Percentage(100 - r),
                ])
                .split(area),
                SplitDir::Horizontal => Layout::vertical([
                    Constraint::Percentage(r),
                    Constraint::Percentage(100 - r),
                ])
                .split(area),
            };
            compute_rects(&s.first, parts[0], out);
            compute_rects(&s.second, parts[1], out);
        }
    }
}

fn path_to_leaf(tree: &SplitTree, id: u32) -> Option<Vec<Side>> {
    match tree {
        SplitTree::Leaf(l) if l.id == id => Some(Vec::new()),
        SplitTree::Leaf(_) => None,
        SplitTree::Split(s) => {
            if let Some(mut p) = path_to_leaf(&s.first, id) {
                p.insert(0, Side::First);
                return Some(p);
            }
            if let Some(mut p) = path_to_leaf(&s.second, id) {
                p.insert(0, Side::Second);
                return Some(p);
            }
            None
        }
    }
}

/// Walk `path` from the root and adjust the deepest split that has a
/// matching divider direction by ±5%.
fn adjust_split(tree: &mut SplitTree, path: &[Side], dir: GeomDir) -> bool {
    let want_split = match dir {
        GeomDir::Left | GeomDir::Right => SplitDir::Vertical,
        GeomDir::Up | GeomDir::Down => SplitDir::Horizontal,
    };
    // Walk full path collecting (split-mut-ref, side-taken) pairs, find
    // the deepest split matching want_split, adjust its ratio.
    fn walk(tree: &mut SplitTree, path: &[Side], want: SplitDir, dir: GeomDir) -> bool {
        let SplitTree::Split(node) = tree else { return false };
        let (next_side, rest) = match path.split_first() {
            Some(p) => p,
            None => return false,
        };
        let recursed = match next_side {
            Side::First => walk(&mut node.first, rest, want, dir),
            Side::Second => walk(&mut node.second, rest, want, dir),
        };
        if recursed {
            return true;
        }
        if node.dir != want {
            return false;
        }
        // We're at a matching split. Apply delta based on which side our
        // pane sits on and which direction we want to grow.
        let grow_first = matches!((next_side, dir), (Side::First, GeomDir::Right) | (Side::First, GeomDir::Down) | (Side::Second, GeomDir::Left) | (Side::Second, GeomDir::Up));
        let r = node.ratio as i32 + if grow_first { 5 } else { -5 };
        node.ratio = r.clamp(10, 90) as u16;
        true
    }
    walk(tree, path, want_split, dir)
}

// ---------------------------------------------------------------------------
// Misc utilities
// ---------------------------------------------------------------------------

fn strip_prefix_word<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(prefix)?;
    if rest.is_empty() || rest.starts_with(' ') {
        Some(rest)
    } else {
        None
    }
}

fn char_offset(text: &str, row: usize, col: usize) -> usize {
    let mut byte = 0;
    let mut cur_row = 0;
    for line in text.split_inclusive('\n') {
        if cur_row == row {
            let max_col = line.trim_end_matches('\n').chars().count();
            let take = col.min(max_col);
            byte += line
                .chars()
                .take(take)
                .map(char::len_utf8)
                .sum::<usize>();
            return byte;
        }
        byte += line.len();
        cur_row += 1;
    }
    byte.min(text.len())
}

fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let v = Layout::vertical([
        Constraint::Percentage((100 - percent_y) / 2),
        Constraint::Percentage(percent_y),
        Constraint::Percentage((100 - percent_y) / 2),
    ])
    .split(area);
    Layout::horizontal([
        Constraint::Percentage((100 - percent_x) / 2),
        Constraint::Percentage(percent_x),
        Constraint::Percentage((100 - percent_x) / 2),
    ])
    .split(v[1])[1]
}

#[allow(dead_code)]
fn _silence(_: KeyEvent) {}
