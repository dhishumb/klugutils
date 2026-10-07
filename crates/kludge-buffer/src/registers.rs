//! vim registers and macros, behind edtui's clipboard hook.
//!
//! edtui yanks, deletes and puts through one `ClipboardTrait`; a buffer
//! installs a [`RegisterClipboard`] there, which routes each call by the
//! register the key sequence named (`"a`, `"A` appends, `"0` the last
//! yank, `"_` the blackhole, `"+` / `"*` and no prefix the system
//! clipboard, so plain `y` / `p` behave as before). The store is shared
//! (`Rc`), so the Editor tab hands one [`Registers`] to every buffer it
//! opens and `"ayy` in one file pastes with `"ap` in another. Macros
//! (`q{a-z}` ... `q`, `@{a-z}`, `@@`) keep their keys here too.

use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use crossterm::event::{KeyCode, KeyEvent};
use edtui::clipboard::{Clipboard, ClipboardTrait};

/// The register store. Cheap to clone (an `Rc`).
#[derive(Clone)]
pub struct Registers(Rc<RefCell<Store>>);

struct Store {
    /// The system clipboard, made on first use (arboard is not free).
    system: Option<Box<dyn ClipboardTrait>>,
    named: BTreeMap<char, String>,
    last_yank: String,
    /// The register the current command writes / reads, if any.
    target: Option<char>,
    /// The current command is a yank (so `"0` follows it).
    yanking: bool,
    macros: BTreeMap<char, Vec<KeyEvent>>,
    last_macro: Option<char>,
}

impl Default for Registers {
    fn default() -> Self {
        Self::new()
    }
}

impl Registers {
    /// A store over the real system clipboard.
    #[must_use]
    pub fn new() -> Self {
        Self(Rc::new(RefCell::new(Store {
            system: None,
            named: BTreeMap::new(),
            last_yank: String::new(),
            target: None,
            yanking: false,
            macros: BTreeMap::new(),
            last_macro: None,
        })))
    }

    /// A store whose "system clipboard" is `system` (tests).
    #[must_use]
    pub fn with_system(system: impl ClipboardTrait + 'static) -> Self {
        let r = Self::new();
        r.0.borrow_mut().system = Some(Box::new(system));
        r
    }

    /// A store whose "system clipboard" is a string in memory (hosts'
    /// tests: `get(None)` reads back what a viewer yanked).
    #[must_use]
    pub fn in_memory() -> Self {
        Self::with_system(edtui::clipboard::InternalClipboard::default())
    }

    /// The clipboard to install on an `EditorState`.
    #[must_use]
    pub fn clipboard(&self) -> RegisterClipboard {
        RegisterClipboard(self.clone())
    }

    /// Route the next edtui clipboard calls through register `r` (`None`:
    /// the unnamed / system one) and say whether they are a yank.
    pub fn begin(&self, r: Option<char>, yanking: bool) {
        let mut s = self.0.borrow_mut();
        s.target = r;
        s.yanking = yanking;
    }

    /// Back to the unnamed register after a command.
    pub fn end(&self) {
        let mut s = self.0.borrow_mut();
        s.target = None;
        s.yanking = false;
    }

    /// The text of register `r` (`'"'` / `None` is the system clipboard).
    #[must_use]
    pub fn get(&self, r: Option<char>) -> String {
        self.0.borrow_mut().read(r)
    }

    /// Store `text` in register `r` directly (block yanks, tests).
    pub fn set(&self, r: Option<char>, text: String, yank: bool) {
        let mut s = self.0.borrow_mut();
        let (t, y) = (s.target, s.yanking);
        s.target = r;
        s.yanking = yank;
        s.write(text);
        s.target = t;
        s.yanking = y;
    }

    /// Save a recorded macro into register `r`.
    pub fn set_macro(&self, r: char, keys: Vec<KeyEvent>) {
        let mut s = self.0.borrow_mut();
        let r = r.to_ascii_lowercase();
        s.named.insert(r, keys_text(&keys));
        s.macros.insert(r, keys);
    }

    /// The keys of macro `r` (`'@'` = the last one played).
    #[must_use]
    pub fn macro_keys(&self, r: char) -> Option<(char, Vec<KeyEvent>)> {
        let s = self.0.borrow();
        let r = if r == '@' {
            s.last_macro?
        } else {
            r.to_ascii_lowercase()
        };
        s.macros.get(&r).map(|k| (r, k.clone()))
    }

    /// Remember `r` as the last macro played (`@@`).
    pub fn played(&self, r: char) {
        self.0.borrow_mut().last_macro = Some(r);
    }

    /// `:reg`: one line, `"x text` per non-empty register, each text cut
    /// to 24 characters with newlines as `^J`.
    #[must_use]
    pub fn listing(&self) -> String {
        let s = self.0.borrow();
        let mut parts = Vec::new();
        let show = |t: &str| -> String {
            let flat: String = t.replace('\n', "^J").replace('\t', "^I");
            if flat.chars().count() > 24 {
                let cut: String = flat.chars().take(24).collect();
                format!("{cut}...")
            } else {
                flat
            }
        };
        if !s.last_yank.is_empty() {
            parts.push(format!("\"0 {}", show(&s.last_yank)));
        }
        for (k, v) in &s.named {
            if !v.is_empty() {
                parts.push(format!("\"{k} {}", show(v)));
            }
        }
        if parts.is_empty() {
            "registers: all empty".into()
        } else {
            parts.join("  ")
        }
    }
}

impl Store {
    fn system(&mut self) -> &mut Box<dyn ClipboardTrait> {
        self.system
            .get_or_insert_with(|| Box::new(Clipboard::default()))
    }

    fn write(&mut self, text: String) {
        if self.yanking {
            self.last_yank = text.clone();
        }
        match self.target {
            Some('_') => {}
            Some(c @ 'a'..='z') => {
                self.named.insert(c, text.clone());
                self.system().set_text(text);
            }
            Some(c @ 'A'..='Z') => {
                let e = self.named.entry(c.to_ascii_lowercase()).or_default();
                // A linewise append stays linewise (edtui's `\n` prefix).
                e.push_str(&text);
                let all = e.clone();
                self.system().set_text(all);
            }
            Some('0') => self.last_yank = text,
            _ => self.system().set_text(text),
        }
    }

    fn read(&mut self, r: Option<char>) -> String {
        match r {
            Some('_') => String::new(),
            Some('0') => self.last_yank.clone(),
            Some(c) if c.is_ascii_alphabetic() => self
                .named
                .get(&c.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default(),
            _ => self.system().get_text(),
        }
    }
}

/// The `ClipboardTrait` a buffer installs on edtui.
#[derive(Clone)]
pub struct RegisterClipboard(Registers);

impl ClipboardTrait for RegisterClipboard {
    fn set_text(&mut self, text: String) {
        self.0.0.borrow_mut().write(text);
    }

    fn get_text(&mut self) -> String {
        let mut s = self.0.0.borrow_mut();
        let t = s.target;
        s.read(t)
    }
}

/// A macro's keys as text, for `:reg`.
fn keys_text(keys: &[KeyEvent]) -> String {
    keys.iter()
        .map(|k| match k.code {
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Esc => "<Esc>".into(),
            KeyCode::Enter => "<CR>".into(),
            KeyCode::Backspace => "<BS>".into(),
            KeyCode::Tab => "<Tab>".into(),
            other => format!("<{other:?}>"),
        })
        .collect()
}

/// Whether `c` names a register a `"` prefix can select.
#[must_use]
pub fn is_register(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c, '0' | '_' | '+' | '*' | '"')
}

#[cfg(test)]
mod tests {
    use super::*;
    use edtui::clipboard::InternalClipboard;

    #[test]
    fn named_append_yank_and_blackhole() {
        let r = Registers::with_system(InternalClipboard::default());
        let mut c = r.clipboard();
        r.begin(Some('a'), true);
        c.set_text("one".into());
        r.end();
        assert_eq!(r.get(Some('a')), "one");
        assert_eq!(r.get(Some('0')), "one");
        assert_eq!(r.get(None), "one", "a named yank also fills the unnamed");
        r.begin(Some('A'), false);
        c.set_text("two".into());
        r.end();
        assert_eq!(r.get(Some('a')), "onetwo");
        assert_eq!(r.get(Some('0')), "one", "a delete leaves \"0 alone");
        r.begin(Some('_'), false);
        c.set_text("gone".into());
        r.end();
        assert_eq!(r.get(None), "onetwo", "the blackhole keeps the clipboard");
        r.begin(Some('a'), false);
        assert_eq!(c.get_text(), "onetwo");
        r.end();
        assert!(r.listing().contains("\"a onetwo"));
    }
}
