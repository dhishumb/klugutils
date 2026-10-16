//! Plan test 5 (`viewer_vocabulary`): every key of the read-only viewer
//! rule run against both viewer types - a [`DocView`] and a read-only
//! [`Buffer`] - with the same expected cursor / selection / clipboard
//! outcome; the edit keys are inert and the mode says `read-only`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use edtui::EditorMode;
use edtui::clipboard::InternalClipboard;
use ratatui::{Terminal, backend::TestBackend};

use crate::Buffer;
use crate::json_view::{DocKey, DocView, JsonDoc};
use crate::registers::Registers;

const TEXT: &str = "alpha beta.gamma\n  delta (eps)\n\nzeta {\n  eta\n}\nlast line";

fn key_of(c: char) -> KeyEvent {
    match c {
        '\n' => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        '\x1b' => KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        // Stand-ins for the keys with no character: Home (`^A`), End (`^E`).
        '\u{1}' => KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        '\u{5}' => KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        c if c.is_ascii_uppercase() => KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT),
        c => KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
    }
}

/// The two viewer types behind one driver.
trait Viewer {
    fn feed(&mut self, keys: &str);
    fn press(&mut self, code: KeyCode);
    fn pos(&self) -> (usize, usize);
    fn clip(&self) -> String;
    fn text(&self) -> String;
    fn selecting(&self) -> bool;
    fn mode(&mut self) -> String;
}

struct Doc {
    doc: JsonDoc,
    view: DocView,
    clip: String,
}

impl Doc {
    fn new() -> Self {
        let doc = JsonDoc::plain(TEXT.to_string(), "txt");
        let mut view = DocView::for_doc(&doc, false);
        view.height = 3;
        Self {
            doc,
            view,
            clip: String::new(),
        }
    }
    fn run(&mut self, k: KeyEvent) {
        match self.view.handle_key(&self.doc, &k) {
            DocKey::Copy { text, .. } => self.clip = text,
            DocKey::CopyAll => self.clip = self.doc.text.clone(),
            _ => {}
        }
    }
}

impl Viewer for Doc {
    fn feed(&mut self, keys: &str) {
        for c in keys.chars() {
            self.run(key_of(c));
        }
    }
    fn press(&mut self, code: KeyCode) {
        self.run(KeyEvent::new(code, KeyModifiers::NONE));
    }
    fn pos(&self) -> (usize, usize) {
        (self.view.cursor, self.view.keys.col)
    }
    fn clip(&self) -> String {
        self.clip.trim_end_matches('\n').to_string()
    }
    fn text(&self) -> String {
        self.doc.text.clone()
    }
    fn selecting(&self) -> bool {
        self.view.selecting()
    }
    fn mode(&mut self) -> String {
        self.view.mode_label().to_string()
    }
}

struct Buf {
    b: Buffer,
    regs: Registers,
}

impl Buf {
    fn new() -> Self {
        let mut b = Buffer::readonly("[viewer]".into(), TEXT, None);
        let regs = Registers::with_system(InternalClipboard::default());
        b.set_registers(regs.clone());
        Self { b, regs }
    }
}

impl Viewer for Buf {
    fn feed(&mut self, keys: &str) {
        for c in keys.chars() {
            self.b
                .handle_event(&crossterm::event::Event::Key(key_of(c)));
        }
    }
    fn press(&mut self, code: KeyCode) {
        let k = KeyEvent::new(code, KeyModifiers::NONE);
        self.b.handle_event(&crossterm::event::Event::Key(k));
    }
    fn pos(&self) -> (usize, usize) {
        (self.b.editor.cursor.row, self.b.editor.cursor.col)
    }
    fn clip(&self) -> String {
        // edtui keeps a linewise yank's newline (leading) in the register.
        self.regs.get(None).trim_matches('\n').to_string()
    }
    fn text(&self) -> String {
        self.b.text()
    }
    fn selecting(&self) -> bool {
        self.b.editor.mode == EditorMode::Visual
    }
    fn mode(&mut self) -> String {
        let mut term = Terminal::new(TestBackend::new(60, 6)).unwrap();
        term.draw(|f| self.b.render_with_focus(f, f.area(), true))
            .unwrap();
        let buf = term.backend().buffer().clone();
        // The modeline (the screen, row by row).
        (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .map(|p| buf[p].symbol().to_string())
            .collect()
    }
}

/// `(keys from the top, cursor after)`: one row per motion of the rule.
const MOTIONS: &[(&str, (usize, usize))] = &[
    ("l", (0, 1)),
    ("3l", (0, 3)),
    ("lh", (0, 0)),
    ("j", (1, 0)),
    ("jk", (0, 0)),
    ("2j", (2, 0)),
    ("w", (0, 6)),
    ("2w", (0, 10)),
    ("wwb", (0, 6)),
    ("e", (0, 4)),
    ("W", (0, 6)),
    ("2W", (1, 2)),
    ("2wB", (0, 6)),
    ("EE", (0, 15)),
    ("$", (0, 15)),
    ("j$", (1, 12)),
    ("j^", (1, 2)),
    ("j$0", (1, 0)),
    ("j\u{5}", (1, 12)),
    ("j\u{5}\u{1}", (1, 0)),
    ("G", (6, 0)),
    ("Ggg", (0, 0)),
    ("3G", (2, 0)),
    ("4gg", (3, 0)),
    ("}", (2, 0)),
    ("G{", (2, 0)),
    ("j$%", (1, 8)),
    ("3j$%", (5, 0)),
    ("/delta\n", (1, 2)),
    ("/a\nn", (0, 9)),
    ("/a\nnN", (0, 4)),
    ("G?eta\n", (4, 2)),
    ("G?eta\nn", (3, 1)),
    ("G?eta\nnN", (4, 2)),
];

/// `(keys, what the clipboard holds after)`.
const YANKS: &[(&str, &str)] = &[
    ("vey", "alpha"),
    ("wvey", "beta"),
    ("vjy", "alpha beta.gamma\n "),
    ("Vjy", "alpha beta.gamma\n  delta (eps)"),
    ("yy", "alpha beta.gamma"),
    ("j2yy", "  delta (eps)"),
    ("Y", TEXT),
];

fn check(name: &str, mk: &dyn Fn() -> Box<dyn Viewer>) {
    for (keys, want) in MOTIONS {
        let mut v = mk();
        v.feed(keys);
        assert_eq!(v.pos(), *want, "{name}: {keys:?}");
    }
    for (keys, want) in YANKS {
        let mut v = mk();
        v.feed(keys);
        assert_eq!(v.clip(), *want, "{name}: {keys:?}");
        assert!(!v.selecting(), "{name}: {keys:?} leaves visual mode");
    }
    // PgDn / PgUp move a page and back.
    let mut v = mk();
    v.mode(); // a frame first: the page is the window's height
    v.press(KeyCode::PageDown);
    let down = v.pos().0;
    assert!(down > 0, "{name}: PgDn");
    v.press(KeyCode::PageUp);
    assert!(v.pos().0 < down, "{name}: PgUp");
    // `zz` keeps the cursor where it is.
    let mut v = mk();
    v.feed("3jzz");
    assert_eq!(v.pos(), (3, 0), "{name}: zz");
    // `Esc` drops a selection; a count before `j` moves that many.
    let mut v = mk();
    v.feed("vl");
    assert!(v.selecting(), "{name}: v selects");
    v.press(KeyCode::Esc);
    assert!(!v.selecting(), "{name}: Esc drops the selection");
    let mut v = mk();
    v.feed("V");
    assert!(v.selecting(), "{name}: V selects");
    assert!(v.mode().contains("read-only"), "{name}: {}", v.mode());
    v.press(KeyCode::Esc);
    // Edit keys are inert: nothing changes, the mode stays read-only.
    for &k in crate::viewer::EDIT_KEYS {
        let mut v = mk();
        v.feed("j");
        let before = v.pos();
        v.feed(&format!("{k}"));
        v.feed("w\x1b");
        v.feed(&format!("{k}{k}"));
        v.press(KeyCode::Esc);
        assert_eq!(v.text(), TEXT, "{name}: {k} edited");
        assert!(v.pos().0 >= before.0, "{name}: {k}");
        assert!(v.mode().contains("read-only"), "{name}: {k}: {}", v.mode());
    }
    // Visual-mode edits too.
    let mut v = mk();
    v.feed("vjd");
    v.feed("\x1bVx\x1bvp\x1b");
    assert_eq!(v.text(), TEXT, "{name}: visual edits");
}

#[test]
fn viewer_vocabulary() {
    check("DocView", &|| Box::new(Doc::new()));
    check("read-only Buffer", &|| Box::new(Buf::new()));
}
