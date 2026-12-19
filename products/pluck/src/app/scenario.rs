//! The scenarios' panel (`src/scenarios/`, docs/TESTING.md): the real
//! `PluckApp` the daemon makes (`with_registry`), its sources over the
//! scenario's scratch folder (`Registry::in_dir`), driven the way the
//! window drives it, one whole frame at a time (`frame_ui`, exactly what
//! `eframe::App::ui` runs), with no window: events go in through the
//! channel `main::dispatch` uses, keys and typed text as egui hands them
//! over, and what each frame painted is read back as text ([`Screen`]):
//! the header (the search field and its hint), the body (rows, a detail,
//! a run view, the preview pane), the footer as drawn, and which row is
//! highlighted.
//!
//! Waiting is on what is on screen ([`Panel::wait`]): frames are pumped
//! until the condition holds or [`REACT`] passes, then the scenario fails
//! with the screen and every footer message seen. No fixed sleeps.

use super::*;

/// How long a reaction (a worker's answer, a run's output, a footer
/// message) may take before the scenario fails: a hang catcher, never the
/// assertion. Debug builds, several scenarios at once.
pub const REACT: Duration = Duration::from_secs(20);

/// What one frame painted, as text.
#[derive(Clone, Debug, Default)]
pub struct Screen {
    /// The panel is shown (Esc at the top hides it).
    pub visible: bool,
    /// The header band: the search field's text or hint, the crumbs.
    pub header: Vec<String>,
    /// Between header and footer, top to bottom: each line the pieces
    /// painted at one height, left to right, two spaces apart.
    pub body: Vec<String>,
    /// The footer as drawn (`footer_drawn`): the keys, or a message.
    pub footer: String,
    /// The body line under the selection highlight.
    pub selected: Option<usize>,
}

impl Screen {
    /// `text` anywhere on screen.
    pub fn has(&self, text: &str) -> bool {
        self.header.iter().any(|l| l.contains(text))
            || self.body.iter().any(|l| l.contains(text))
            || self.footer.contains(text)
    }

    /// The first body line holding `text`.
    pub fn line(&self, text: &str) -> Option<&str> {
        self.body
            .iter()
            .find(|l| l.contains(text))
            .map(String::as_str)
    }

    /// The highlighted body line ("" when none).
    pub fn selected_line(&self) -> &str {
        self.selected
            .and_then(|i| self.body.get(i))
            .map_or("", String::as_str)
    }

    /// Everything, for a failure.
    pub fn dump(&self) -> String {
        let mut s = String::new();
        if !self.visible {
            s.push_str("(the panel is hidden)\n");
        }
        for l in &self.header {
            s.push_str(&format!("  [header] {l}\n"));
        }
        for (i, l) in self.body.iter().enumerate() {
            let mark = if Some(i) == self.selected { ">" } else { " " };
            s.push_str(&format!("{mark} {l}\n"));
        }
        s.push_str(&format!("  [footer] {}\n", self.footer));
        s
    }
}

/// The panel under test (module docs).
pub struct Panel {
    ctx: egui::Context,
    app: PluckApp,
    tx: Sender<Event>,
    size: egui::Vec2,
    started: Instant,
    screen: Screen,
    /// Every footer message seen (`status`), in order, once each.
    said: Vec<String>,
    /// Every footer drawn while shown, in order, once each change.
    footers: Vec<String>,
}

impl Panel {
    /// The real panel over `registry`, hidden, as the daemon starts it.
    /// Pastes are recorded (`Pastes::RECORDED`), never the clipboard.
    pub fn new(registry: Registry) -> Panel {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let mut app = PluckApp::with_registry(&ctx, rx, registry, true);
        app.pastes = Pastes::RECORDED;
        let mut p = Panel {
            ctx,
            app,
            tx,
            size: egui::vec2(760.0, 640.0),
            started: Instant::now(),
            screen: Screen::default(),
            said: Vec::new(),
            footers: Vec::new(),
        };
        p.frame();
        p
    }

    /// The panel's size from now on (points).
    pub fn set_size(&mut self, w: f32, h: f32) {
        self.size = egui::vec2(w, h);
        self.frame();
    }

    /// An event as a hotkey or `pluck show` sends it (`main::dispatch`),
    /// then a frame.
    pub fn send(&mut self, ev: Event) -> &Screen {
        self.tx.send(ev).expect("the panel's channel");
        self.frame()
    }

    /// The launcher's hotkey: the main menu.
    pub fn summon(&mut self) -> &Screen {
        self.send(Event::ShowMenu)
    }

    /// A key with modifiers, then a frame to show what it did.
    pub fn press(&mut self, key: Key, modifiers: Modifiers) -> &Screen {
        self.frame_with(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.frame()
    }

    pub fn key(&mut self, key: Key) -> &Screen {
        self.press(key, Modifiers::NONE)
    }

    pub fn ctrl(&mut self, key: Key) -> &Screen {
        self.press(key, Modifiers::CTRL)
    }

    pub fn shift(&mut self, key: Key) -> &Screen {
        self.press(key, Modifiers::SHIFT)
    }

    /// Typed, one character a frame, as a keyboard hands it over.
    pub fn type_text(&mut self, text: &str) -> &Screen {
        for c in text.chars() {
            self.frame_with(vec![egui::Event::Text(c.to_string())]);
        }
        self.frame()
    }

    /// One frame with no input.
    pub fn frame(&mut self) -> &Screen {
        self.frame_with(Vec::new())
    }

    /// Frames for `d`, at a frame's pace, for what has no sign to wait
    /// on (a key that may only say "checking…" while versions are read).
    pub fn pump(&mut self, d: Duration) -> &Screen {
        let until = Instant::now() + d;
        while Instant::now() < until {
            self.frame();
            std::thread::sleep(Duration::from_millis(15));
        }
        self.frame()
    }

    /// Unreleased (`app::keep`): the panel's clock `d` from now, as the
    /// alarm wakes it (`App::logic`, then a frame to read it back): the
    /// hourly sweep when due, the values gone `VALUES_HOLD` after a hide.
    pub fn later(&mut self, d: Duration) -> &Screen {
        self.app.tick(Instant::now() + d);
        self.frame()
    }

    /// Issei's arena: nodes alive, ids made, freed ids read.
    pub fn issei_arena(&self) -> (usize, usize, u64) {
        self.app
            .registry
            .issei
            .as_ref()
            .map_or((0, 0, 0), |i| i.arena())
    }

    /// The last frame's screen.
    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// Every footer message seen so far.
    pub fn said(&self) -> &[String] {
        &self.said
    }

    /// Whether a footer message holding `text` was shown.
    pub fn was_said(&self, text: &str) -> bool {
        self.said
            .iter()
            .chain(&self.footers)
            .any(|s| s.contains(text))
    }

    /// Frames until `cond` holds on the screen; the scenario fails with
    /// the screen after `REACT`.
    #[track_caller]
    pub fn wait(&mut self, what: &str, cond: impl Fn(&Screen) -> bool) -> &Screen {
        self.wait_for(what, REACT, cond)
    }

    #[track_caller]
    pub fn wait_for(
        &mut self,
        what: &str,
        timeout: Duration,
        cond: impl Fn(&Screen) -> bool,
    ) -> &Screen {
        let until = Instant::now() + timeout;
        loop {
            self.frame();
            if cond(&self.screen) {
                return &self.screen;
            }
            if Instant::now() >= until {
                panic!(
                    "timed out after {timeout:?} waiting for: {what}\n{}\nfooter messages seen: {:#?}\nfooters drawn: {:#?}",
                    self.screen.dump(),
                    self.said,
                    self.footers
                );
            }
            // A frame's pace while something works on a thread.
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// Frames until `text` is on screen.
    #[track_caller]
    pub fn wait_text(&mut self, text: &str) -> &Screen {
        self.wait(&format!("{text:?} on screen"), |s| s.has(text))
    }

    /// Frames until a footer message holding `text` was shown.
    #[track_caller]
    pub fn wait_said(&mut self, text: &str) {
        let until = Instant::now() + REACT;
        while !self.was_said(text) {
            self.frame();
            if Instant::now() >= until {
                panic!(
                    "timed out after {REACT:?} waiting for the footer to say {text:?}\n{}\nfooter messages seen: {:#?}\nfooters drawn: {:#?}",
                    self.screen.dump(),
                    self.said,
                    self.footers
                );
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// Down until the highlighted line holds `text` (at most 60 rows),
    /// failing with the screen.
    #[track_caller]
    pub fn select(&mut self, text: &str) -> &Screen {
        // Down to the end (the highlight stops moving), then up to the top.
        for key in [Key::ArrowDown, Key::ArrowUp] {
            for _ in 0..60 {
                if self.screen.selected_line().contains(text) {
                    return &self.screen;
                }
                let was = (self.screen.selected, self.screen.body.clone());
                self.key(key);
                if (self.screen.selected, self.screen.body.clone()) == was {
                    break;
                }
            }
        }
        if self.screen.selected_line().contains(text) {
            return &self.screen;
        }
        panic!(
            "no row holding {text:?} to highlight\n{}",
            self.screen.dump()
        );
    }

    /// The panel's search field, as typed so far.
    pub fn query(&self) -> &str {
        &self.app.query
    }

    fn frame_with(&mut self, events: Vec<egui::Event>) -> &Screen {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            time: Some(self.started.elapsed().as_secs_f64()),
            events,
            ..Default::default()
        };
        // The window has the keyboard while shown, as the hotkey leaves it.
        if let Some(v) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
            v.focused = Some(self.app.visible);
        }
        let app = &mut self.app;
        let out = self.ctx.run_ui(input, |ui| app.frame_ui(ui));
        // Nothing is uploaded: the font atlas the pass made is dropped.
        let mut out = out;
        out.textures_delta.clear();
        self.screen = read_screen(&self.app, &self.ctx, &out.shapes, self.size);
        if let Some((msg, _)) = &self.app.status
            && self.said.last() != Some(msg)
        {
            self.said.push(msg.clone());
        }
        // What the footer drew (a source's line may reach it without
        // `status`): kept too, each change once.
        if self.screen.visible
            && !self.screen.footer.is_empty()
            && self.footers.last() != Some(&self.screen.footer)
        {
            self.footers.push(self.screen.footer.clone());
        }
        &self.screen
    }
}

/// One painted piece of text: where, and what.
struct Piece {
    y: f32,
    x: f32,
    text: String,
}

/// What `shapes` painted, as a [`Screen`].
fn read_screen(
    app: &PluckApp,
    ctx: &egui::Context,
    shapes: &[egui::epaint::ClippedShape],
    size: egui::Vec2,
) -> Screen {
    let selection = app.palette(ctx).selection;
    let mut pieces = Vec::new();
    let mut highlight: Option<Rect> = None;
    fn walk(s: &egui::Shape, sel: Color32, out: &mut Vec<Piece>, hl: &mut Option<Rect>) {
        match s {
            egui::Shape::Text(t) => {
                for row in &t.galley.rows {
                    // A row and its hint are one galley: a gap wider than
                    // a space between two glyphs is two spaces.
                    let mut text = String::new();
                    let mut end: Option<f32> = None;
                    for g in &row.row.glyphs {
                        if end.is_some_and(|e| g.pos.x - e > 6.0) {
                            text.push_str("  ");
                        }
                        text.push(g.chr);
                        end = Some(g.pos.x + g.advance_width);
                    }
                    if text.trim().is_empty() {
                        continue;
                    }
                    let r = row.rect().translate(t.pos.to_vec2());
                    out.push(Piece {
                        y: r.center().y,
                        x: r.left(),
                        text,
                    });
                }
            }
            egui::Shape::Rect(r) if r.fill == sel && sel != Color32::TRANSPARENT => {
                // The widest one: the row's highlight, not a chip.
                if hl.is_none_or(|h| r.rect.width() > h.width()) {
                    *hl = Some(r.rect);
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, sel, out, hl)),
            _ => {}
        }
    }
    for c in shapes {
        // Clipped away: not on screen.
        if c.clip_rect.width() <= 0.0 || c.clip_rect.height() <= 0.0 {
            continue;
        }
        walk(&c.shape, selection, &mut pieces, &mut highlight);
    }
    pieces.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut lines: Vec<(f32, Vec<Piece>)> = Vec::new();
    for p in pieces {
        match lines.last_mut() {
            Some((y, v)) if (p.y - *y).abs() < 5.0 => v.push(p),
            _ => lines.push((p.y, vec![p])),
        }
    }
    let mut screen = Screen {
        visible: app.visible,
        footer: app.footer_drawn.clone(),
        ..Default::default()
    };
    for (y, mut v) in lines {
        v.sort_by(|a, b| a.x.total_cmp(&b.x));
        let line = v
            .iter()
            .map(|p| p.text.trim_end())
            .collect::<Vec<_>>()
            .join("  ");
        if y < HEADER_HEIGHT {
            screen.header.push(line);
        } else if y > size.y - FOOTER_HEIGHT {
            // The footer is read from what was drawn (`footer_drawn`);
            // the tuck hint beside it is the same in every view.
        } else {
            if highlight.is_some_and(|h| y >= h.top() && y <= h.bottom())
                && screen.selected.is_none()
            {
                screen.selected = Some(screen.body.len());
            }
            screen.body.push(line);
        }
    }
    screen
}
