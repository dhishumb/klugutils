//! `:preview` - the rendered markdown of a buffer in a vertical split at
//! the right of the panes (`kludge_buffer::markdown::MarkdownView`, the
//! read-only vim viewer). It follows its buffer: re-laid out when the
//! text changes (cached by the buffer's `text_rev` and the pane width)
//! and, while it doesn't have the keys, scrolled to the heading above the
//! buffer's cursor. `:q` in it closes it; `:preview!` (`<leader> m o`)
//! opens the file in `[ui] markdown_viewer` instead.

use super::*;
use kludge_buffer::markdown::{self, External, Launch, MarkdownView};

/// The open preview.
pub(crate) struct MdPreview {
    /// The buffer it follows.
    pub path: PathBuf,
    pub view: MarkdownView,
    /// The buffer's `text_rev` last pulled.
    pub rev: u64,
    /// The buffer's cursor row last followed.
    pub cursor_row: usize,
}

/// A markdown buffer: by path, or a scratch with the `md` grammar.
fn is_markdown_buffer(buf: &Buffer) -> bool {
    markdown::is_markdown_path(&buf.path)
}

impl EditorTab {
    /// `:preview` / `<leader> m p`: open the preview on the active
    /// buffer (retarget it when it shows another one). The keys stay in
    /// the buffer; `<leader> l` from the rightmost pane (or `<leader> m p`
    /// again) moves them to the preview.
    pub(crate) fn open_preview(&mut self) {
        let Some(buf) = self.active_buffer() else {
            self.set_status(":preview needs a buffer".into(), StatusKind::Error);
            return;
        };
        if !is_markdown_buffer(buf) {
            self.set_status(
                format!(":preview: {} is not markdown", short_name(&buf.path)),
                StatusKind::Error,
            );
            return;
        }
        let path = buf.path.clone();
        if self.md_preview.as_ref().is_some_and(|p| p.path == path) {
            // Already showing it: `<leader> m p` again moves the keys.
            self.preview_focused = !self.preview_focused;
            return;
        }
        let rev = buf.text_rev();
        let row = buf.editor.cursor.row;
        let mut view = MarkdownView::new(buf.text());
        view.set_source(view.source().to_string(), rev);
        view.follow_source_line(row);
        self.md_preview = Some(MdPreview {
            path,
            view,
            rev,
            cursor_row: row,
        });
        self.preview_focused = false;
        self.set_status(
            "preview: <leader> l focuses it, :q there closes it".into(),
            StatusKind::Info,
        );
    }

    /// Close the preview (`:q` in it, or its buffer closed).
    pub(crate) fn close_preview(&mut self) {
        self.md_preview = None;
        self.preview_focused = false;
    }

    /// `:preview!` / `<leader> m o`: the active buffer's file in `[ui]
    /// markdown_viewer` with the session's child env - a terminal viewer
    /// on the user's terminal (`TabAction::SuspendAndRun`, back in
    /// `after_resume`), the OS opener detached on a worker (its report
    /// lands in `poll`).
    pub(crate) fn launch_preview_external(&mut self) {
        let Some(buf) = self.active_buffer() else {
            self.set_status(":preview! needs a buffer".into(), StatusKind::Error);
            return;
        };
        let path = buf.path.clone();
        if !path.is_file() {
            self.set_status(
                ":preview!: the buffer has no file on disk (:w <path> first)".into(),
                StatusKind::Error,
            );
            return;
        }
        let dirty = buf.dirty;
        let note = if dirty {
            " (unsaved changes are not in it)"
        } else {
            ""
        };
        match markdown::open_external(
            &self.markdown_viewer,
            &path,
            self.ctx.cwd(),
            self.ctx.child_env(),
        ) {
            External::Terminal { action, name } => {
                self.pending_action = Some(action);
                if dirty {
                    self.set_status(
                        format!("{name} showed {} as saved{note}", short_name(&path)),
                        StatusKind::Info,
                    );
                } else {
                    self.status = None;
                }
                self.md_viewer_running = Some(name);
            }
            External::Detached(launch) => {
                self.md_launch = Some(launch);
                self.set_status(
                    format!("opening {}{note} ...", short_name(&path)),
                    StatusKind::Info,
                );
            }
        }
    }

    /// Back from a `SuspendAndRun`: whether it was the markdown viewer
    /// (then a failed exit is the status line; a clean one says nothing).
    pub(crate) fn md_viewer_resumed(&mut self, success: bool) -> bool {
        let Some(name) = self.md_viewer_running.take() else {
            return false;
        };
        if !success {
            self.set_status(format!("{name} exited with an error"), StatusKind::Error);
        }
        true
    }

    /// Follow the buffer (from `poll`): pull its text when its revision
    /// moved, and the cursor's line while the preview doesn't have the
    /// keys. Closes the preview when its buffer is gone. Whether anything
    /// changed.
    pub(crate) fn sync_preview(&mut self) -> bool {
        let mut changed = false;
        if let Some(r) = self.md_launch.as_ref().and_then(Launch::poll) {
            self.md_launch = None;
            match r {
                Ok(m) => self.set_status(m, StatusKind::Info),
                Err(e) => self.set_status(e, StatusKind::Error),
            }
            changed = true;
        }
        let Some(p) = self.md_preview.as_mut() else {
            return changed;
        };
        let Some(buf) = self.buffers.iter().find(|b| b.path == p.path) else {
            self.close_preview();
            return true;
        };
        let rev = buf.text_rev();
        let row = buf.editor.cursor.row;
        if rev != p.rev {
            p.view.set_source(buf.text(), rev);
            p.rev = rev;
            changed = true;
        }
        if row != p.cursor_row || changed {
            p.cursor_row = row;
            if !self.preview_focused {
                p.view.follow_source_line(row);
            }
            changed = true;
        }
        changed
    }

    /// One key while the preview has the focus: the viewer vocabulary;
    /// `:` opens the command line (`:q` closes the preview); `Esc` with
    /// nothing to drop or `h` at column 0 hands the keys back to the
    /// panes; the leader works (`<leader> h` back too).
    pub(crate) fn preview_key(&mut self, key: &KeyEvent) {
        if self.leader_pending {
            self.leader_pending = false;
            match key.code {
                KeyCode::Char('h') | KeyCode::Left => self.preview_focused = false,
                KeyCode::Char('m') => self.leader_m_pending = true,
                code => {
                    let _ = self.handle_leader_key(code);
                }
            }
            return;
        }
        if self.leader_m_pending {
            self.leader_m_pending = false;
            self.handle_leader_m_key(key.code);
            return;
        }
        let regs = self.registers.clone();
        let Some(p) = self.md_preview.as_mut() else {
            self.preview_focused = false;
            return;
        };
        let pane = p.view.pane();
        if !pane.busy() {
            match key.code {
                KeyCode::Char(c)
                    if c == self.leader_char && key.modifiers == KeyModifiers::NONE =>
                {
                    self.leader_pending = true;
                    return;
                }
                KeyCode::Char(':') => {
                    self.command = Some(":".into());
                    self.status = None;
                    return;
                }
                KeyCode::Char('h') | KeyCode::Left if pane.at_left_edge() => {
                    self.preview_focused = false;
                    return;
                }
                _ => {}
            }
        }
        match p.view.key(key, &regs) {
            PaneKey::Pass if key.code == KeyCode::Esc => {
                if p.view.pane_mut().view.search.take().is_none() {
                    self.preview_focused = false;
                }
            }
            PaneKey::Pass | PaneKey::Done => {}
            PaneKey::Note(n) => self.set_status(n, StatusKind::Info),
            PaneKey::Error(e) => self.set_status(e, StatusKind::Error),
        }
    }

    /// `<leader> m <key>`: `p` the preview (open / move the keys), `o`
    /// the external viewer.
    pub(crate) fn handle_leader_m_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char('p') => self.open_preview(),
            KeyCode::Char('o') => self.launch_preview_external(),
            KeyCode::Esc => self.set_status("cancelled".into(), StatusKind::Info),
            _ => self.set_status(
                "markdown: p preview | o open in viewer".into(),
                StatusKind::Info,
            ),
        }
    }

    /// Draw the preview pane into `area` (bordered; laid out to the
    /// inner width).
    pub(crate) fn render_preview_pane(&mut self, frame: &mut Frame, area: Rect) {
        let focused = self.preview_focused;
        let Some(p) = self.md_preview.as_mut() else {
            return;
        };
        p.view.ensure(area.width.saturating_sub(2) as usize);
        let pane = p.view.pane();
        let title = format!(
            " preview: {}  L{}/{} {} ",
            short_name(&p.path),
            pane.view.cursor + 1,
            pane.doc.lines(),
            pane.view.mode_label()
        );
        let border = if focused {
            Color::LightMagenta
        } else {
            Color::DarkGray
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(title, Style::default().fg(Color::LightCyan)))
            .border_style(Style::default().fg(border));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        p.view.render(frame, inner, focused, None);
    }
}

fn short_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// The focused preview's keys.
pub(crate) const EDITOR_PREVIEW_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "h j k l w b e 0 $",
        "move",
        "vim motions over the rendered markdown (read-only; counts: 3j)",
    ),
    (
        "gg G { } % PgUp PgDn zz",
        "jump",
        "Top / bottom, paragraphs, the matching bracket, a page, centre",
    ),
    (
        "v V y yy Y",
        "copy",
        "Select chars / lines of the rendered text and copy them",
    ),
    ("/ ? n N", "search", "Search the rendered text"),
    (":q", "close", "Close the preview"),
    (
        "Esc / h at col 0 / <leader> h",
        "back",
        "Hand the keys back to the buffer (the preview follows it)",
    ),
    (
        "<leader> m o",
        "md viewer",
        "Open the file in [ui] markdown_viewer (:preview!)",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::{Duration, Instant};

    struct Fx {
        tab: EditorTab,
        dir: PathBuf,
        _rt: tokio::runtime::Runtime,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn fx(name: &str, doc: &str) -> Fx {
        let dir = std::env::temp_dir().join(format!("kludge-ed-md-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        std::fs::write(dir.join("doc.md"), doc).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut tab = EditorTab::new(
            Arc::new(LspManager::new(rt.handle().clone())),
            Arc::new(Config::default()),
            Arc::new(NoKv),
            None,
            SessionCtx::new(dir.clone(), "sh".into()),
            kludge_buffer::new_shared_docs(),
        );
        tab.registers = kludge_buffer::registers::Registers::in_memory();
        tab.open_or_focus(dir.join("doc.md"));
        Fx { tab, dir, _rt: rt }
    }

    struct NoKv;
    impl KvStore for NoKv {
        fn get(&self, _: &str, _: &[u8]) -> kludge_storage::StorageResult<Option<Vec<u8>>> {
            Ok(None)
        }
        fn put(&self, _: &str, _: &[u8], _: &[u8]) -> kludge_storage::StorageResult<()> {
            Ok(())
        }
        fn delete(&self, _: &str, _: &[u8]) -> kludge_storage::StorageResult<()> {
            Ok(())
        }
        fn iter(
            &self,
            _: &str,
            _: usize,
            _: usize,
        ) -> kludge_storage::StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
            Ok(Vec::new())
        }
        fn iter_keys(
            &self,
            _: &str,
            _: usize,
            _: usize,
        ) -> kludge_storage::StorageResult<Vec<Vec<u8>>> {
            Ok(Vec::new())
        }
        fn len(&self, _: &str) -> kludge_storage::StorageResult<usize> {
            Ok(0)
        }
        fn clear(&self, _: &str) -> kludge_storage::StorageResult<()> {
            Ok(())
        }
        fn tables(&self) -> kludge_storage::StorageResult<Vec<String>> {
            Ok(Vec::new())
        }
        fn flush(&self) -> kludge_storage::StorageResult<()> {
            Ok(())
        }
    }

    fn key(tab: &mut EditorTab, code: KeyCode) {
        let m = match code {
            KeyCode::Char(c) if c.is_uppercase() => KeyModifiers::SHIFT,
            _ => KeyModifiers::NONE,
        };
        tab.handle_event(&Event::Key(KeyEvent::new(code, m)));
    }

    fn keys(tab: &mut EditorTab, s: &str) {
        for c in s.chars() {
            match c {
                '\n' => key(tab, KeyCode::Enter),
                '\x1b' => key(tab, KeyCode::Esc),
                c => key(tab, KeyCode::Char(c)),
            }
        }
    }

    fn leader(tab: &mut EditorTab, then: &str) {
        let l = tab.leader_char;
        key(tab, KeyCode::Char(l));
        keys(tab, then);
    }

    fn screen(tab: &mut EditorTab) -> String {
        let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
        term.draw(|f| tab.render(f, f.area())).unwrap();
        let buf = term.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    /// Plan test 4: `:preview` opens the split (rendered: no `#`, no
    /// `**`), follows an edit, `<leader> l` gives it the keys (`V j y`
    /// yanks rendered rows), `:q` closes it; `<leader> m p` opens it too.
    #[test]
    fn preview_opens_follows_an_edit_and_q_closes_it() {
        let mut f = fx("follow", "# Title\n\nSome **bold** text.\n\n- one\n- two\n");
        keys(&mut f.tab, ":preview\n");
        assert!(
            f.tab.md_preview.is_some(),
            "{:?}",
            f.tab.status.as_ref().map(|s| &s.0)
        );
        assert!(!f.tab.preview_focused, "the keys stay in the buffer");
        f.tab.poll();
        let s = screen(&mut f.tab);
        assert!(s.contains("preview: doc.md"), "{s}");
        assert!(s.contains("Some bold text."), "{s}");
        // Typing in the buffer re-renders the preview.
        keys(&mut f.tab, "Goadded **line**\x1b");
        assert!(f.tab.poll(), "the edit is noticed");
        let s = screen(&mut f.tab);
        assert!(s.contains("added line"), "{s}");
        assert!(
            s.contains("added **line**"),
            "the buffer still has the source: {s}"
        );
        // `<leader> l` from the rightmost pane focuses the preview.
        leader(&mut f.tab, "l");
        assert!(f.tab.preview_focused);
        let regs = f.tab.registers.clone();
        keys(&mut f.tab, "ggVjy");
        assert_eq!(regs.get(None), "Title\n=====");
        // Edit keys are inert there; the buffer is untouched.
        keys(&mut f.tab, "dd");
        assert!(active_text(&f.tab).starts_with("# Title"));
        // `:q` in the preview closes the preview, not the buffer.
        keys(&mut f.tab, ":q\n");
        assert!(f.tab.md_preview.is_none() && !f.tab.preview_focused);
        assert_eq!(f.tab.buffers.len(), 1);
        // `<leader> m p` opens it again.
        leader(&mut f.tab, "mp");
        assert!(f.tab.md_preview.is_some());
        // Closing its buffer closes it.
        keys(&mut f.tab, ":q!\n");
        f.tab.poll();
        assert!(f.tab.md_preview.is_none());
    }

    fn active_text(tab: &EditorTab) -> String {
        tab.active_buffer().map(Buffer::text).unwrap_or_default()
    }

    #[test]
    fn preview_refuses_a_non_markdown_buffer() {
        let mut f = fx("refuse", "x\n");
        std::fs::write(f.dir.join("a.rs"), "fn main() {}\n").unwrap();
        let p = f.dir.join("a.rs");
        f.tab.open_or_focus(p);
        keys(&mut f.tab, ":preview\n");
        assert!(f.tab.md_preview.is_none());
        assert!(
            f.tab
                .status
                .as_ref()
                .is_some_and(|s| s.0.contains("not markdown"))
        );
    }

    /// `:preview!` with `[ui] markdown_viewer` set posts a `SuspendAndRun`
    /// of it (the shell runs it on the user's terminal; nothing spawned
    /// here), and a failed exit says so after the resume; a missing
    /// default `mdx` falls back to the OS opener, detached, and says so;
    /// neither on `PATH`: the error.
    #[cfg(unix)]
    #[test]
    fn preview_bang_launches_the_viewer() {
        use std::os::unix::fs::PermissionsExt;
        let mut f = fx("bang", "# x\n");
        let out = f.dir.join("argv.txt");
        let viewer = f.dir.join("fakemd");
        std::fs::write(
            &viewer,
            format!("#!/bin/sh\necho \"$@\" > {}\n", out.display()),
        )
        .unwrap();
        std::fs::set_permissions(&viewer, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cfg = Config::default();
        cfg.ui.markdown_viewer = format!("{} --watch", viewer.display());
        f.tab.config_changed(&Arc::new(cfg));
        keys(&mut f.tab, ":preview!\n");
        let Some(TabAction::SuspendAndRun { program, args, cwd }) = f.tab.take_pending_action()
        else {
            panic!("a terminal viewer is a SuspendAndRun");
        };
        assert_eq!(program, viewer.display().to_string());
        assert_eq!(
            args,
            [
                "--watch".to_string(),
                f.dir.join("doc.md").display().to_string()
            ]
        );
        assert_eq!(cwd, f.dir);
        assert!(
            f.tab.md_launch.is_none() && !out.exists(),
            "nothing spawned"
        );
        f.tab.after_resume(false);
        let status = f.tab.status.clone().map(|s| s.0).unwrap_or_default();
        assert_eq!(status, "fakemd exited with an error");
        // A clean exit says nothing; `<leader> m o` is the same launch.
        leader(&mut f.tab, "mo");
        assert!(matches!(
            f.tab.take_pending_action(),
            Some(TabAction::SuspendAndRun { .. })
        ));
        f.tab.after_resume(true);
        assert!(
            f.tab.status.is_none(),
            "{:?}",
            f.tab.status.as_ref().map(|s| &s.0)
        );

        // The default `mdx` not installed: the OS opener (a fake one on
        // the session's PATH), detached, and the status says so.
        let bin = f.dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let opener_out = f.dir.join("opener.txt");
        let opener = bin.join(markdown::os_opener());
        std::fs::write(
            &opener,
            format!("#!/bin/sh\necho \"$@\" > {}\n", opener_out.display()),
        )
        .unwrap();
        std::fs::set_permissions(&opener, std::fs::Permissions::from_mode(0o755)).unwrap();
        f.tab
            .ctx
            .set_child_env(vec![("PATH".into(), bin.display().to_string())]);
        f.tab.config_changed(&Arc::new(Config::default()));
        leader(&mut f.tab, "mo");
        assert!(f.tab.take_pending_action().is_none());
        let deadline = Instant::now() + Duration::from_secs(60);
        while f.tab.md_launch.is_some() && Instant::now() < deadline {
            f.tab.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        let status = f.tab.status.clone().map(|s| s.0).unwrap_or_default();
        assert_eq!(
            status,
            format!("mdx not found: opened with {}", markdown::os_opener())
        );
        let argv = loop {
            if let Ok(t) = std::fs::read_to_string(&opener_out)
                && t.ends_with('\n')
            {
                break t;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(argv.trim(), f.dir.join("doc.md").display().to_string());

        // Neither the viewer nor the opener on the PATH.
        let empty = f.dir.join("empty-bin");
        std::fs::create_dir_all(&empty).unwrap();
        f.tab
            .ctx
            .set_child_env(vec![("PATH".into(), empty.display().to_string())]);
        leader(&mut f.tab, "mo");
        while f.tab.md_launch.is_some() && Instant::now() < deadline {
            f.tab.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        let (status, kind) = f.tab.status.clone().expect("a status");
        assert_eq!(
            status,
            format!(
                "markdown viewer not found on PATH: mdx (nor {})",
                markdown::os_opener()
            )
        );
        assert!(matches!(kind, StatusKind::Error));
    }

    /// Measurement: a keystroke in a 500-line markdown buffer with the
    /// preview open - `poll` (pull + re-layout) and the frame - printed
    /// as a PROBE line. The bound is a hang-catcher.
    #[test]
    fn probe_preview_rerender_per_keystroke() {
        let mut doc = String::new();
        for i in 0..120 {
            doc.push_str(&format!(
                "## Section {i}\n\nSome *text* with `code` and a [link](https://x.dev/{i}).\n\n"
            ));
            if i % 10 == 0 {
                doc.push_str("```rust\nfn f() -> u32 { 1 }\n```\n");
            }
        }
        assert!(doc.lines().count() >= 500);
        let mut f = fx("probe", &doc);
        keys(&mut f.tab, ":preview\n");
        f.tab.poll();
        let _ = screen(&mut f.tab);
        keys(&mut f.tab, "Go");
        let mut worst = Duration::ZERO;
        let mut total = Duration::ZERO;
        let n = 20;
        let mut term = Terminal::new(TestBackend::new(60, 40)).unwrap();
        for _ in 0..n {
            key(&mut f.tab, KeyCode::Char('x'));
            let t = Instant::now();
            // The pull + re-layout, and the preview pane's frame.
            f.tab.poll();
            term.draw(|fr| f.tab.render_preview_pane(fr, fr.area()))
                .unwrap();
            let took = t.elapsed();
            worst = worst.max(took);
            total += took;
        }
        let layouts = f.tab.md_preview.as_ref().map_or(0, |p| p.view.layouts());
        let highlights = f
            .tab
            .md_preview
            .as_ref()
            .map_or(0, |p| p.view.code_highlights());
        eprintln!(
            "PROBE editor md preview re-render per keystroke (500 lines): mean {:.2} ms, worst {:.2} ms ({layouts} layouts, {highlights} code highlights)",
            total.as_secs_f64() * 1e3 / n as f64,
            worst.as_secs_f64() * 1e3
        );
        assert!(
            highlights <= 2,
            "the code blocks are cached across keystrokes"
        );
        assert!(worst < Duration::from_secs(10));
    }
}
