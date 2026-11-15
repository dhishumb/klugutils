//! Macro recording: `q{a-z}` starts, `q` stops, and the keys typed in
//! between go into the register (see `registers.rs`, which also keeps
//! them for `@{a-z}` / `@@`). The buffer feeds every key through
//! [`MacroRecorder::push`] while recording; replay runs the keys through
//! `Buffer::handle_event` again, so a macro does exactly what typing did.

use crossterm::event::KeyEvent;

/// An in-progress recording.
#[derive(Clone, Debug, Default)]
pub struct MacroRecorder {
    rec: Option<(char, Vec<KeyEvent>)>,
}

impl MacroRecorder {
    /// Start recording into register `r`.
    pub fn start(&mut self, r: char) {
        self.rec = Some((r, Vec::new()));
    }

    /// The register being recorded into, for the modeline.
    #[must_use]
    pub fn recording(&self) -> Option<char> {
        self.rec.as_ref().map(|(r, _)| *r)
    }

    /// Record one key.
    pub fn push(&mut self, k: KeyEvent) {
        if let Some((_, keys)) = self.rec.as_mut() {
            keys.push(k);
        }
    }

    /// Stop; returns the register and the keys (without the closing `q`).
    pub fn stop(&mut self) -> Option<(char, Vec<KeyEvent>)> {
        let (r, mut keys) = self.rec.take()?;
        // The `q` that stopped it was pushed before it was recognised.
        if keys
            .last()
            .is_some_and(|k| matches!(k.code, crossterm::event::KeyCode::Char('q')))
        {
            keys.pop();
        }
        Some((r, keys))
    }
}
