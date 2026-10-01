//! The key-level vim grammar edtui's exact-sequence keymap can't
//! express: counts, operator-pending (`d{motion}`, `ci(`), find-char
//! (`f{c}`, `;`, `,`), `r{c}`, the `g` and `z` prefixes, and `.`.
//!
//! Pure state machines. [`VimKeys::feed`] turns one key into an
//! [`Outcome`]; the buffer runs the resulting [`Command`] against edtui
//! (whose actions carry the undo capture and the yank register).
//! [`DotRecorder`] remembers the keys of the last change for `.`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use edtui::actions::kludge::{Find, Motion, Operator, Target, TextObject};

/// The `z` chord's second keys, for the which-key sheet and the help.
pub const Z_KEYS: &[&str] = &[
    "a", "o", "c", "v", "R", "M", "j", "k", "J", "K", "z", "t", "b",
];

/// What a completed key sequence asks the buffer to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Not ours: feed the key to edtui, `count` times as one undo group.
    PassThrough {
        count: usize,
    },
    Move {
        motion: Motion,
        count: usize,
    },
    Operate {
        op: Operator,
        target: Target,
        count: usize,
    },
    Replace {
        ch: char,
        count: usize,
    },
    Join {
        spaces: bool,
        count: usize,
    },
    /// `z` then this key: folds (`a o c v R M j k J K`) and scrolling
    /// (`z t b`).
    Z(char),
    /// `]z` (`end = true`) / `[z`: the last line / the header of the
    /// innermost open fold around the cursor.
    FoldEdge {
        end: bool,
    },
    /// `.`, with the count that overrides the recorded one.
    Dot {
        count: Option<usize>,
    },
}

/// The result of feeding one key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Consumed; waiting for more keys.
    Pending,
    /// A pending sequence was abandoned (Esc, or a key that fits nowhere).
    Cancelled,
    Run(Command),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pending {
    #[default]
    None,
    G,
    Z,
    /// `[` (`false`) or `]` (`true`) waiting for its `z`.
    Bracket(bool),
    Find {
        forward: bool,
        till: bool,
    },
    Replace,
    Op(Operator),
    OpG(Operator),
    OpObject(Operator, bool),
    OpFind(Operator, bool, bool),
}

/// Counts, operator-pending and the other multi-key forms.
#[derive(Clone, Debug, Default)]
pub struct VimKeys {
    count: Option<usize>,
    op_count: Option<usize>,
    pending: Pending,
    last_find: Option<Find>,
}

/// `Some(c)` for a character key with no modifier beyond Shift.
#[must_use]
pub fn plain_char(key: &KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Char(c) if (key.modifiers - KeyModifiers::SHIFT).is_empty() => Some(c),
        _ => None,
    }
}

/// Terminals disagree about Shift on character keys; edtui's keymap
/// wants it on uppercase letters and off everything else.
#[must_use]
pub fn normalize(key: &KeyEvent) -> KeyEvent {
    let mut k = *key;
    if let KeyCode::Char(c) = k.code
        && (k.modifiers - KeyModifiers::SHIFT).is_empty()
    {
        k.modifiers = if c.is_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
    }
    k
}

fn push_digit(slot: &mut Option<usize>, d: char) {
    let v = d.to_digit(10).unwrap_or(0) as usize;
    *slot = Some(
        slot.unwrap_or(0)
            .saturating_mul(10)
            .saturating_add(v)
            .min(99_999),
    );
}

/// The motion a key names when it follows an operator.
fn motion_for(key: &KeyEvent, c: Option<char>) -> Option<Motion> {
    Some(match (key.code, c) {
        (KeyCode::Left, _) | (_, Some('h')) => Motion::Left,
        (KeyCode::Right, _) | (_, Some('l')) => Motion::Right,
        (KeyCode::Down, _) | (_, Some('j')) => Motion::Down,
        (KeyCode::Up, _) | (_, Some('k')) => Motion::Up,
        (KeyCode::Home, _) | (_, Some('0')) => Motion::LineStart,
        (KeyCode::End, _) | (_, Some('$')) => Motion::LineEnd,
        (_, Some('w')) => Motion::WordForward { big: false },
        (_, Some('W')) => Motion::WordForward { big: true },
        (_, Some('b')) => Motion::WordBackward { big: false },
        (_, Some('B')) => Motion::WordBackward { big: true },
        (_, Some('e')) => Motion::WordEnd { big: false },
        (_, Some('E')) => Motion::WordEnd { big: true },
        (_, Some('^')) => Motion::FirstNonBlank,
        (_, Some('G')) => Motion::LastRow,
        (_, Some('}')) => Motion::ParagraphForward,
        (_, Some('{')) => Motion::ParagraphBackward,
        (_, Some('%')) => Motion::MatchingBracket,
        (_, Some('H')) => Motion::ScreenTop,
        (_, Some('M')) => Motion::ScreenMiddle,
        (_, Some('L')) => Motion::ScreenBottom,
        (_, Some('n')) => Motion::SearchNext,
        (_, Some('N')) => Motion::SearchPrevious,
        _ => return None,
    })
}

impl VimKeys {
    /// True while a count, operator, find or prefix waits for more keys.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.count.is_some() || self.pending != Pending::None
    }

    /// True while `z` waits for its second key — the which-key level.
    #[must_use]
    pub fn z_pending(&self) -> bool {
        self.pending == Pending::Z
    }

    /// Drop anything pending.
    pub fn reset(&mut self) {
        self.count = None;
        self.op_count = None;
        self.pending = Pending::None;
    }

    fn total(&mut self) -> usize {
        let n = self.count.take().unwrap_or(1) * self.op_count.take().unwrap_or(1);
        n.max(1)
    }

    fn find(&mut self, forward: bool, till: bool, ch: char) -> Find {
        let f = Find { ch, forward, till };
        self.last_find = Some(f);
        f
    }

    fn repeat_find(&self, reverse: bool) -> Option<Motion> {
        let f = self.last_find?;
        Some(Motion::RepeatFind(if reverse { f.reversed() } else { f }))
    }

    /// Feed one key in normal (`visual = false`) or visual mode.
    pub fn feed(&mut self, key: &KeyEvent, visual: bool) -> Outcome {
        let c = plain_char(key);
        if key.code == KeyCode::Esc {
            let was = self.is_pending();
            self.reset();
            return if was {
                Outcome::Cancelled
            } else {
                Outcome::Run(Command::PassThrough { count: 1 })
            };
        }
        let pending = std::mem::take(&mut self.pending);
        match pending {
            Pending::None => self.feed_idle(key, c, visual),
            Pending::G => {
                let explicit = self.count.is_some();
                let n = self.total();
                match c {
                    Some('g') => Outcome::Run(Command::Move {
                        motion: if explicit {
                            Motion::GotoLine(n)
                        } else {
                            Motion::FirstRow
                        },
                        count: 1,
                    }),
                    Some('e') => Outcome::Run(Command::Move {
                        motion: Motion::WordEndBackward { big: false },
                        count: n,
                    }),
                    Some('E') => Outcome::Run(Command::Move {
                        motion: Motion::WordEndBackward { big: true },
                        count: n,
                    }),
                    Some('J') if !visual => Outcome::Run(Command::Join {
                        spaces: false,
                        count: n,
                    }),
                    _ => Outcome::Cancelled,
                }
            }
            Pending::Z => match c {
                Some(ch) => {
                    self.reset();
                    Outcome::Run(Command::Z(ch))
                }
                None => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
            Pending::Bracket(end) => {
                self.reset();
                match c {
                    Some('z') => Outcome::Run(Command::FoldEdge { end }),
                    _ => Outcome::Cancelled,
                }
            }
            Pending::Find { forward, till } => match c {
                Some(ch) => {
                    let f = self.find(forward, till, ch);
                    let n = self.total();
                    Outcome::Run(Command::Move {
                        motion: Motion::Find(f),
                        count: n,
                    })
                }
                None => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
            Pending::Replace => match c {
                Some(ch) => {
                    let n = self.total();
                    Outcome::Run(Command::Replace { ch, count: n })
                }
                None => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
            Pending::Op(op) => self.feed_operator(op, key, c),
            Pending::OpG(op) => {
                let explicit = self.count.is_some() || self.op_count.is_some();
                let n = self.total();
                let motion = match c {
                    Some('g') if explicit => Motion::GotoLine(n),
                    Some('g') => Motion::FirstRow,
                    Some('e') => Motion::WordEndBackward { big: false },
                    Some('E') => Motion::WordEndBackward { big: true },
                    _ => return Outcome::Cancelled,
                };
                let count = if matches!(motion, Motion::GotoLine(_) | Motion::FirstRow) {
                    1
                } else {
                    n
                };
                Outcome::Run(Command::Operate {
                    op,
                    target: Target::Motion(motion),
                    count,
                })
            }
            Pending::OpObject(op, around) => {
                let n = self.total();
                match c.and_then(TextObject::from_key) {
                    Some(object) => Outcome::Run(Command::Operate {
                        op,
                        target: Target::Object { object, around },
                        count: n,
                    }),
                    None => Outcome::Cancelled,
                }
            }
            Pending::OpFind(op, forward, till) => match c {
                Some(ch) => {
                    let f = self.find(forward, till, ch);
                    let n = self.total();
                    Outcome::Run(Command::Operate {
                        op,
                        target: Target::Motion(Motion::Find(f)),
                        count: n,
                    })
                }
                None => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
        }
    }

    fn feed_idle(&mut self, key: &KeyEvent, c: Option<char>, visual: bool) -> Outcome {
        if let Some(d @ '0'..='9') = c
            && (d != '0' || self.count.is_some())
        {
            push_digit(&mut self.count, d);
            return Outcome::Pending;
        }
        match c {
            Some('g') => {
                self.pending = Pending::G;
                Outcome::Pending
            }
            Some('z') if !visual => {
                self.count = None;
                self.pending = Pending::Z;
                Outcome::Pending
            }
            Some(ch @ ('[' | ']')) if !visual => {
                self.count = None;
                self.pending = Pending::Bracket(ch == ']');
                Outcome::Pending
            }
            Some(ch @ ('f' | 't' | 'F' | 'T')) => {
                self.pending = Pending::Find {
                    forward: ch.is_lowercase(),
                    till: ch.eq_ignore_ascii_case(&'t'),
                };
                Outcome::Pending
            }
            Some(ch @ (';' | ',')) => {
                let n = self.total();
                match self.repeat_find(ch == ',') {
                    Some(motion) => Outcome::Run(Command::Move { motion, count: n }),
                    None => Outcome::Cancelled,
                }
            }
            Some('G') => {
                let explicit = self.count.is_some();
                let n = self.total();
                Outcome::Run(Command::Move {
                    motion: if explicit {
                        Motion::GotoLine(n)
                    } else {
                        Motion::LastRow
                    },
                    count: 1,
                })
            }
            Some('r') if !visual => {
                self.pending = Pending::Replace;
                Outcome::Pending
            }
            Some(ch @ ('d' | 'c' | 'y' | '>' | '<')) if !visual => {
                if let Some(op) = Operator::from_key(ch) {
                    self.pending = Pending::Op(op);
                }
                Outcome::Pending
            }
            Some('J') if !visual => {
                let n = self.total();
                Outcome::Run(Command::Join {
                    spaces: true,
                    count: n,
                })
            }
            // Aliases, parsed here so their counts are native (`3Y` yanks
            // three lines, not one line three times).
            Some(ch @ ('Y' | 'S' | 'C' | 's' | 'D')) if !visual => {
                let n = self.total();
                let (op, target) = match ch {
                    'Y' => (Operator::Yank, Target::Lines),
                    'S' => (Operator::Change, Target::Lines),
                    'C' => (Operator::Change, Target::Motion(Motion::LineEnd)),
                    's' => (Operator::Change, Target::Motion(Motion::Right)),
                    _ => (Operator::Delete, Target::Motion(Motion::LineEnd)),
                };
                Outcome::Run(Command::Operate {
                    op,
                    target,
                    count: n,
                })
            }
            Some('.') if !visual => {
                let count = self.count.take();
                Outcome::Run(Command::Dot { count })
            }
            _ => {
                let _ = key;
                let n = self.total();
                Outcome::Run(Command::PassThrough { count: n })
            }
        }
    }

    fn feed_operator(&mut self, op: Operator, key: &KeyEvent, c: Option<char>) -> Outcome {
        if let Some(d @ '0'..='9') = c
            && (d != '0' || self.op_count.is_some())
        {
            push_digit(&mut self.op_count, d);
            self.pending = Pending::Op(op);
            return Outcome::Pending;
        }
        match c {
            Some(ch) if ch == op.key() || ch == '_' => {
                let n = self.total();
                return Outcome::Run(Command::Operate {
                    op,
                    target: Target::Lines,
                    count: n,
                });
            }
            Some('g') => {
                self.pending = Pending::OpG(op);
                return Outcome::Pending;
            }
            Some(ch @ ('i' | 'a')) => {
                self.pending = Pending::OpObject(op, ch == 'a');
                return Outcome::Pending;
            }
            Some(ch @ ('f' | 't' | 'F' | 'T')) => {
                self.pending =
                    Pending::OpFind(op, ch.is_lowercase(), ch.eq_ignore_ascii_case(&'t'));
                return Outcome::Pending;
            }
            Some(ch @ (';' | ',')) => {
                let n = self.total();
                return match self.repeat_find(ch == ',') {
                    Some(m) => Outcome::Run(Command::Operate {
                        op,
                        target: Target::Motion(m),
                        count: n,
                    }),
                    None => Outcome::Cancelled,
                };
            }
            Some('G') => {
                let explicit = self.count.is_some() || self.op_count.is_some();
                let n = self.total();
                let motion = if explicit {
                    Motion::GotoLine(n)
                } else {
                    Motion::LastRow
                };
                return Outcome::Run(Command::Operate {
                    op,
                    target: Target::Motion(motion),
                    count: 1,
                });
            }
            _ => {}
        }
        match motion_for(key, c) {
            Some(m) => {
                let n = self.total();
                Outcome::Run(Command::Operate {
                    op,
                    target: Target::Motion(m),
                    count: n,
                })
            }
            None => {
                self.reset();
                Outcome::Cancelled
            }
        }
    }
}

/// Key-level state a `Buffer` keeps for the vim grammar and `.`.
#[derive(Clone, Debug, Default)]
pub struct KeyState {
    pub vim: VimKeys,
    pub dot: DotRecorder,
    /// A command is being recorded for `.`.
    pub recording: bool,
    /// Keys are being replayed by `.` — don't record them.
    pub replaying: bool,
    /// The command just run was a jump (search, `{n}G`): a cursor that
    /// lands inside a closed fold opens it instead of snapping out.
    pub jumped: bool,
}

/// Remembers the keys of the last change, for `.`.
///
/// The buffer calls [`DotRecorder::start`] when a key arrives with
/// nothing pending in normal mode, [`DotRecorder::push`] for every key,
/// and [`DotRecorder::finish`] once the buffer is back to that settled
/// state. If the text changed in between, those keys are the new last
/// change — an insert (`ciwfoo<Esc>`) is recorded whole because the
/// buffer isn't settled until it's back in normal mode.
#[derive(Clone, Debug, Default)]
pub struct DotRecorder {
    current: Vec<KeyEvent>,
    last: Vec<KeyEvent>,
    start_rev: u64,
}

impl DotRecorder {
    /// Begin a command at text revision `rev`.
    pub fn start(&mut self, rev: u64) {
        self.current.clear();
        self.start_rev = rev;
    }

    /// Record one key of the command in progress.
    pub fn push(&mut self, key: KeyEvent) {
        self.current.push(key);
    }

    /// The command ended at text revision `rev`.
    pub fn finish(&mut self, rev: u64) {
        let keys = std::mem::take(&mut self.current);
        if rev != self.start_rev && !excluded(&keys) {
            self.last = keys;
        }
    }

    /// The keys `.` replays.
    #[must_use]
    pub fn last(&self) -> &[KeyEvent] {
        &self.last
    }
}

/// Undo, redo, `.` itself and `:` commands change text but aren't
/// changes `.` repeats.
fn excluded(keys: &[KeyEvent]) -> bool {
    let first = keys
        .iter()
        .find(|k| !matches!(plain_char(k), Some('0'..='9')));
    match first {
        None => true,
        Some(k) => {
            k.code == KeyCode::Char('r') && k.modifiers.contains(KeyModifiers::CONTROL)
                || matches!(plain_char(k), Some('u' | 'U' | '.' | ':'))
        }
    }
}

/// `keys` with its leading count replaced by `count` (kept when `None`).
#[must_use]
pub fn with_count(keys: &[KeyEvent], count: Option<usize>) -> Vec<KeyEvent> {
    let Some(n) = count else { return keys.to_vec() };
    let mut i = 0;
    while i < keys.len() {
        match plain_char(&keys[i]) {
            Some('1'..='9') => i += 1,
            Some('0') if i > 0 => i += 1,
            _ => break,
        }
    }
    let mut out: Vec<KeyEvent> = n
        .to_string()
        .chars()
        .map(|d| KeyEvent::new(KeyCode::Char(d), KeyModifiers::NONE))
        .collect();
    out.extend_from_slice(&keys[i..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(c: char) -> KeyEvent {
        normalize(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }

    fn feed_all(v: &mut VimKeys, s: &str) -> Vec<Outcome> {
        s.chars().map(|c| v.feed(&k(c), false)).collect()
    }

    #[test]
    fn counts_prefix_commands_and_zero_stays_a_motion() {
        let mut v = VimKeys::default();
        let out = feed_all(&mut v, "5j");
        assert_eq!(out[1], Outcome::Run(Command::PassThrough { count: 5 }));
        let out = feed_all(&mut v, "0");
        assert_eq!(out[0], Outcome::Run(Command::PassThrough { count: 1 }));
        let out = feed_all(&mut v, "10G");
        assert_eq!(
            out[2],
            Outcome::Run(Command::Move {
                motion: Motion::GotoLine(10),
                count: 1
            })
        );
    }

    #[test]
    fn operator_counts_multiply() {
        let mut v = VimKeys::default();
        let out = feed_all(&mut v, "2d3w");
        assert_eq!(
            out[3],
            Outcome::Run(Command::Operate {
                op: Operator::Delete,
                target: Target::Motion(Motion::WordForward { big: false }),
                count: 6
            })
        );
        assert!(!v.is_pending());
    }

    #[test]
    fn pending_states_report_and_esc_cancels() {
        let mut v = VimKeys::default();
        for s in ["3", "d", "f", "z", "g", "r", "di"] {
            feed_all(&mut v, s);
            assert!(v.is_pending(), "{s} is pending");
            assert_eq!(
                v.feed(&KeyEvent::from(KeyCode::Esc), false),
                Outcome::Cancelled
            );
            assert!(!v.is_pending());
        }
    }

    #[test]
    fn dot_recorder_keeps_changes_and_skips_undo() {
        let mut d = DotRecorder::default();
        d.start(1);
        d.push(k('d'));
        d.push(k('d'));
        d.finish(2);
        assert_eq!(d.last().len(), 2);
        d.start(2);
        d.push(k('u'));
        d.finish(3);
        assert_eq!(d.last().len(), 2, "undo isn't a change to repeat");
        d.start(3);
        d.push(k('j'));
        d.finish(3);
        assert_eq!(d.last().len(), 2, "a motion changes nothing");
        let keys = with_count(&[k('2'), k('d'), k('d')], Some(13));
        let s: String = keys.iter().filter_map(plain_char).collect();
        assert_eq!(s, "13dd");
    }
}
