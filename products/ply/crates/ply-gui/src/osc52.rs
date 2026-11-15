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
        // params[2] = base64 payload, or "?" for a query (answered by the app).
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

/// What the window does with one clipboard query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Reply now: the clipboard on `true`, an empty one on `false`.
    Answer(bool),
    /// Held, and nothing was waiting before it: open the prompt.
    Ask,
    /// Held behind a prompt that is already up (or waiting to go up).
    Held,
}

/// `[clipboard] osc52_read` as one window applies it. Under `ask` the
/// first query in a session is held until the user answers the prompt;
/// that answer then covers every later query in the session. Every
/// query is answered in the end, with an empty clipboard if refused, so
/// the program that asked never sits waiting on a reply.
pub struct ReadGate {
    policy: ply_config::Osc52Read,
    /// The prompt's answer for this session (`ask` only).
    decided: Option<bool>,
    /// Queries waiting on the prompt, oldest first: (pane, selection).
    held: Vec<(ply_protocol::PaneId, String)>,
}

impl ReadGate {
    pub fn new(policy: ply_config::Osc52Read) -> Self {
        Self {
            policy,
            decided: None,
            held: Vec::new(),
        }
    }

    pub fn query(&mut self, pane: ply_protocol::PaneId, selection: String) -> Step {
        use ply_config::Osc52Read;
        match (self.policy, self.decided) {
            (Osc52Read::Allow, _) => Step::Answer(true),
            (Osc52Read::Deny, _) => Step::Answer(false),
            (Osc52Read::Ask, Some(allow)) => Step::Answer(allow),
            (Osc52Read::Ask, None) => {
                self.held.push((pane, selection));
                if self.held.len() == 1 {
                    Step::Ask
                } else {
                    Step::Held
                }
            }
        }
    }

    /// The pane the prompt names: the first one still waiting.
    pub fn asker(&self) -> Option<ply_protocol::PaneId> {
        self.held.first().map(|(p, _)| *p)
    }

    /// The user answered the prompt. Returns the held queries, to be
    /// answered with the clipboard if `allow`, empty otherwise.
    pub fn decide(&mut self, allow: bool) -> Vec<(ply_protocol::PaneId, String)> {
        self.decided = Some(allow);
        std::mem::take(&mut self.held)
    }

    /// A pane went away: nobody is left to read its replies.
    pub fn forget_pane(&mut self, pane: ply_protocol::PaneId) {
        self.held.retain(|(p, _)| *p != pane);
    }

    /// The window moved to another session: the answer was for the old
    /// one. Returns the held queries, to be answered empty.
    pub fn new_session(&mut self) -> Vec<(ply_protocol::PaneId, String)> {
        self.decided = None;
        std::mem::take(&mut self.held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use ply_config::Osc52Read;
    use ply_protocol::PaneId;

    #[test]
    fn ask_holds_the_first_query_and_remembers_yes() {
        let mut g = ReadGate::new(Osc52Read::Ask);
        assert_eq!(g.query(PaneId(3), "c".into()), Step::Ask);
        assert_eq!(g.asker(), Some(PaneId(3)));
        // A second query while the prompt is up waits with the first
        // instead of opening another prompt.
        assert_eq!(g.query(PaneId(4), "p".into()), Step::Held);
        assert_eq!(g.asker(), Some(PaneId(3)));
        assert_eq!(
            g.decide(true),
            vec![(PaneId(3), "c".to_string()), (PaneId(4), "p".to_string())]
        );
        assert_eq!(g.asker(), None);
        // The rest of the session is answered without asking.
        assert_eq!(g.query(PaneId(3), "c".into()), Step::Answer(true));
        assert_eq!(g.query(PaneId(5), "c".into()), Step::Answer(true));
    }

    #[test]
    fn ask_remembers_no() {
        let mut g = ReadGate::new(Osc52Read::Ask);
        assert_eq!(g.query(PaneId(1), "c".into()), Step::Ask);
        assert_eq!(g.decide(false), vec![(PaneId(1), "c".to_string())]);
        assert_eq!(g.query(PaneId(1), "c".into()), Step::Answer(false));
    }

    #[test]
    fn ask_starts_over_in_a_new_session() {
        let mut g = ReadGate::new(Osc52Read::Ask);
        g.query(PaneId(1), "c".into());
        g.decide(true);
        assert_eq!(g.query(PaneId(2), "c".into()), Step::Answer(true));
        assert!(g.new_session().is_empty());
        assert_eq!(g.query(PaneId(9), "c".into()), Step::Ask);
        // What was waiting when the session changed is handed back to be
        // refused, not dropped: the asker must get a reply.
        assert_eq!(g.new_session(), vec![(PaneId(9), "c".to_string())]);
        assert_eq!(g.query(PaneId(9), "c".into()), Step::Ask);
    }

    #[test]
    fn closed_pane_leaves_the_prompt() {
        let mut g = ReadGate::new(Osc52Read::Ask);
        g.query(PaneId(1), "c".into());
        g.query(PaneId(2), "c".into());
        g.forget_pane(PaneId(1));
        assert_eq!(g.asker(), Some(PaneId(2)));
        g.forget_pane(PaneId(2));
        assert_eq!(g.asker(), None);
        // Nothing was decided, so the next query asks again.
        assert_eq!(g.query(PaneId(3), "c".into()), Step::Ask);
    }

    #[test]
    fn allow_and_deny_never_ask() {
        let mut g = ReadGate::new(Osc52Read::Allow);
        assert_eq!(g.query(PaneId(1), "c".into()), Step::Answer(true));
        assert_eq!(g.asker(), None);
        let mut g = ReadGate::new(Osc52Read::Deny);
        assert_eq!(g.query(PaneId(1), "c".into()), Step::Answer(false));
        assert_eq!(g.asker(), None);
    }

    fn encode(s: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(s.as_bytes())
    }

    #[test]
    fn captures_osc52_with_bel_terminator() {
        let text = "hello ply";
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
