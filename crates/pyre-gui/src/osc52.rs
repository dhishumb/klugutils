// OSC 52 sniffer.
//
// vim and tmux can write to the system clipboard via the OSC 52 escape:
//
//   ESC ] 52 ; <selection> ; <base64-payload> (BEL | ESC \)
//
// We wire `vte::Parser` alongside the vt100 grid parser so each chunk of PTY
// output is double-parsed: vt100 updates the grid, vte calls `osc_dispatch`
// on every OSC. When the params name selection 52 we base64-decode the
// payload and hand it back to the caller (who pipes it into arboard).

use base64::Engine;
use vte::{Parser, Perform};

/// What a pane asked of the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Write this text to the clipboard.
    Set(String),
    /// Send the clipboard back as `OSC 52 ; <selection> ; <base64>`.
    Query(String),
}

#[derive(Default)]
struct Sink {
    pending: Vec<Event>,
}

impl Perform for Sink {
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        // params[0] = b"52", params[1] = selection ("c", "p", "s", or mix),
        // params[2] = base64 payload (or "?" for a query — which we ignore).
        if params.len() < 3 || params[0] != b"52" {
            return;
        }
        let payload = params[2];
        if payload == b"?" {
            let sel = String::from_utf8_lossy(params[1]).into_owned();
            self.pending
                .push(Event::Query(if sel.is_empty() { "c".into() } else { sel }));
            return;
        }
        if payload.is_empty() {
            return;
        }
        let decoded = match base64::engine::general_purpose::STANDARD.decode(payload) {
            Ok(v) => v,
            Err(_) => return,
        };
        if let Ok(text) = String::from_utf8(decoded) {
            self.pending.push(Event::Set(text));
        }
    }

    fn print(&mut self, _: char) {}
    fn execute(&mut self, _: u8) {}
    fn hook(&mut self, _: &vte::Params, _: &[u8], _: bool, _: char) {}
    fn put(&mut self, _: u8) {}
    fn unhook(&mut self) {}
    fn csi_dispatch(&mut self, _: &vte::Params, _: &[u8], _: bool, _: char) {}
    fn esc_dispatch(&mut self, _: &[u8], _: bool, _: u8) {}
}

pub struct Sniffer {
    parser: Parser,
    sink: Sink,
}

/// The reply to a query: `OSC 52 ; sel ; base64(text) ST`.
pub fn query_reply(selection: &str, text: &str) -> Vec<u8> {
    let payload = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    format!("\x1b]52;{selection};{payload}\x1b\\").into_bytes()
}

impl Default for Sniffer {
    fn default() -> Self {
        Self::new()
    }
}

impl Sniffer {
    pub fn new() -> Self {
        Self {
            parser: Parser::new(),
            sink: Sink::default(),
        }
    }

    /// Feed PTY output through the OSC sniffer. Returns the clipboard
    /// sets and queries the data contained (could be zero or many).
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        for &b in bytes {
            self.parser.advance(&mut self.sink, b);
        }
        std::mem::take(&mut self.sink.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn encode(s: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(s.as_bytes())
    }

    #[test]
    fn captures_osc52_with_bel_terminator() {
        let text = "hello pyre";
        let payload = format!("\x1b]52;c;{}\x07", encode(text));
        let mut s = Sniffer::new();
        let hits = s.feed(payload.as_bytes());
        assert_eq!(hits, vec![Event::Set(text.to_string())]);
    }

    #[test]
    fn captures_osc52_with_st_terminator() {
        let text = "another";
        let payload = format!("\x1b]52;c;{}\x1b\\", encode(text));
        let mut s = Sniffer::new();
        let hits = s.feed(payload.as_bytes());
        assert_eq!(hits, vec![Event::Set(text.to_string())]);
    }

    #[test]
    fn reports_osc52_query() {
        // `?` payload is a query asking the terminal to *send* its clipboard.
        let mut s = Sniffer::new();
        let hits = s.feed(b"\x1b]52;c;?\x07");
        assert_eq!(hits, vec![Event::Query("c".into())]);
        assert_eq!(query_reply("c", "hi"), b"\x1b]52;c;aGk=\x1b\\".to_vec());
    }

    #[test]
    fn ignores_other_osc() {
        let mut s = Sniffer::new();
        let hits = s.feed(b"\x1b]0;some title\x07");
        assert!(hits.is_empty());
    }

    #[test]
    fn handles_split_chunks() {
        let text = "split-write";
        let payload = format!("\x1b]52;c;{}\x07", encode(text));
        let bytes = payload.as_bytes();
        let mid = bytes.len() / 2;
        let mut s = Sniffer::new();
        let first = s.feed(&bytes[..mid]);
        let second = s.feed(&bytes[mid..]);
        assert!(first.is_empty());
        assert_eq!(second, vec![Event::Set(text.to_string())]);
    }
}
