//! The session loop's frames against a held key (`App::run`,
//! `Frontend::input_pending`): keys already waiting are handled before
//! the next draw, every one of them, and the last frame shows them all.
use super::test_support::*;
use super::*;

/// A frontend holding a burst of keys that are all waiting at once (a
/// key repeat faster than the frames), counting the draws and how many
/// keys each one came after.
struct Burst {
    term: ratatui::Terminal<ratatui::backend::TestBackend>,
    keys: std::collections::VecDeque<Event>,
    total: usize,
    /// Keys handled before each draw.
    draws: Vec<usize>,
    /// A repaint owed (an attach) while keys wait.
    owe: bool,
    idle: usize,
}

impl Burst {
    fn new(keys: &str, owe: bool) -> Self {
        let keys: std::collections::VecDeque<Event> = keys
            .chars()
            .map(|c| {
                Event::Key(crossterm::event::KeyEvent::new(
                    KeyCode::Char(c),
                    KeyModifiers::NONE,
                ))
            })
            .collect();
        Self {
            term: ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap(),
            total: keys.len(),
            keys,
            draws: Vec::new(),
            owe,
            idle: 0,
        }
    }

    fn screen(&self) -> String {
        let buf = self.term.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Frontend for Burst {
    fn draw(&mut self, app: &mut App) -> std::io::Result<()> {
        self.draws.push(self.total - self.keys.len());
        let _ = self.term.draw(|f| app.render(f));
        Ok(())
    }
    fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
        let ev = self.keys.pop_front();
        if ev.is_none() {
            self.idle += 1;
        }
        Ok(ev)
    }
    fn input_pending(&mut self) -> bool {
        !self.keys.is_empty()
    }
    fn redraw_requested(&mut self) -> bool {
        std::mem::take(&mut self.owe)
    }
    fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
        Ok(Default::default())
    }
    fn finished(&self) -> bool {
        self.idle > 1
    }
}

fn editor_on_a_long_file(tag: &str) -> App {
    let dir = crate::search::test_dir(tag);
    let file = dir.join("long.txt");
    let text: String = (1..=200).map(|i| format!("line {i}\n")).collect();
    std::fs::write(&file, text).unwrap();
    let mut app = test_app(test_services(), dir);
    app.activate_named("Editor");
    app.tab_mut(app.active).open_path(&file);
    app
}

#[test]
fn a_burst_of_keys_is_handled_before_one_frame() {
    let mut app = editor_on_a_long_file("frame-burst");
    let mut fe = Burst::new(&"j".repeat(60), false);
    app.run(&mut fe).unwrap();
    // Every key was handled (the cursor is on line 61) ...
    assert!(fe.screen().contains("61:1"), "{}", fe.screen());
    // ... the last frame shows all of them, and keys already waiting were
    // not each given a frame (one per `MAX_DEFER` at most; before the
    // change every key drew: 61 frames).
    assert_eq!(fe.draws.last(), Some(&60), "{:?}", fe.draws);
    assert!(fe.draws.len() < 30, "{:?}", fe.draws);
}

#[test]
fn an_owed_repaint_is_drawn_even_with_keys_waiting() {
    let mut app = editor_on_a_long_file("frame-owed");
    let mut fe = Burst::new(&"j".repeat(10), true);
    app.run(&mut fe).unwrap();
    // The attach's repaint went out before the first key ...
    assert_eq!(fe.draws.first(), Some(&0), "{:?}", fe.draws);
    // ... and the burst still ends in a frame that shows all of it.
    assert_eq!(fe.draws.last(), Some(&10), "{:?}", fe.draws);
    assert!(fe.screen().contains("11:1"), "{}", fe.screen());
}
