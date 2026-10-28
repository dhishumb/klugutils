//! The key-level vim grammar edtui's exact-sequence keymap can't
//! express: counts, operator-pending (`d{motion}`, `ci(`), find-char
//! (`f{c}`, `;`, `,`), `r{c}`, the `g` and `z` prefixes, `.`, and the
//! daily-driver set: `gc` comments, vim-surround (`ys` `cs` `ds`, visual
//! `S`), the `ip` / `it` / `ia` objects, registers (`"x`), marks (`m`,
//! `'`, `` ` ``), macros (`q`, `@`), `]d` / `[d` and `gr`.
//!
//! Pure state machines. [`VimKeys::feed`] turns one key into an
//! [`Outcome`]; the buffer runs the resulting [`Command`] against edtui
//! (whose actions carry the undo capture and the yank register).
//! [`DotRecorder`] remembers the keys of the last change for `.`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use edtui::actions::kludge::{Find, Motion, Operator, Target, TextObject};

use crate::surround::Wrap;
use crate::textobj::KObject;

/// The `z` chord's second keys, for the which-key sheet and the help.
pub const Z_KEYS: &[&str] = &[
    "a", "o", "c", "v", "R", "M", "j", "k", "J", "K", "z", "t", "b",
];

/// The `g` chord's second keys (normal mode), for the which-key sheet
/// and the help.
pub const G_KEYS: &[&str] = &[
    "g", "d", "D", "y", "r", "f", "x", "u", "U", "~", "c", "q", "v", "i", "l", ";", ",", "e", "E",
    "J", "j", "k",
];

/// What a case operator does (`gu` / `gU` / `g~`, visual `u` / `U` / `~`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Lower,
    Upper,
    Toggle,
}

impl Case {
    /// The case a key names after `g` (and in visual mode).
    #[must_use]
    pub fn from_key(c: char) -> Option<Self> {
        Some(match c {
            'u' => Self::Lower,
            'U' => Self::Upper,
            '~' => Self::Toggle,
            _ => return None,
        })
    }

    /// The key that doubles the operator into its linewise form (`guu`).
    #[must_use]
    pub fn key(self) -> char {
        match self {
            Self::Lower => 'u',
            Self::Upper => 'U',
            Self::Toggle => '~',
        }
    }

    /// `c` in this case, one char for one (the German sharp s uppercases
    /// to `S`, not `SS`).
    #[must_use]
    pub fn apply(self, c: char) -> char {
        let flip_up = match self {
            Self::Lower => false,
            Self::Upper => true,
            Self::Toggle => !c.is_uppercase(),
        };
        if flip_up {
            c.to_uppercase().next().unwrap_or(c)
        } else {
            c.to_lowercase().next().unwrap_or(c)
        }
    }
}

/// What an operator acts on: one of edtui's targets, or a kludge object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpTarget {
    Edtui(Target),
    K { obj: KObject, around: bool },
}

/// What a completed key sequence asks the buffer to do.
#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// `d` / `c` / `y` / `>` / `<` over a kludge object (`dip`, `cit`).
    KOperate {
        op: Operator,
        obj: KObject,
        around: bool,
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
    /// `gc{motion}` / `gcc`: toggle comments over the lines it covers.
    Comment {
        target: OpTarget,
        count: usize,
    },
    /// Visual `gc`.
    CommentVisual,
    /// `ys{motion}{char}` / `yss{char}`.
    SurroundAdd {
        target: OpTarget,
        count: usize,
        with: Wrap,
    },
    /// `cs{old}{new}`.
    SurroundChange {
        old: char,
        new: Wrap,
    },
    /// `ds{char}`.
    SurroundDelete(char),
    /// Visual `S{char}`.
    SurroundVisual(Wrap),
    /// Visual `i…` / `a…` with an edtui object.
    SelectObject {
        object: TextObject,
        around: bool,
    },
    /// Visual `ip` / `at` / `ia` …
    SelectK {
        obj: KObject,
        around: bool,
    },
    /// `m{c}`.
    Mark(char),
    /// `'{c}` (`exact = false`) / `` `{c} ``.
    GotoMark {
        mark: char,
        exact: bool,
    },
    /// `q{a-z}`: start recording.
    MacroStart(char),
    /// `@{a-z}` / `@@` (`'@'`).
    MacroPlay {
        reg: char,
        count: usize,
    },
    /// `]d` (`next`) / `[d`: the next / previous diagnostic, wrapping.
    DiagJump {
        next: bool,
    },
    /// `gr`: LSP references.
    References,
    /// `gd`: go to the definition (the LSP, then this file, then the
    /// code index - the host's fallback).
    Definition,
    /// `gD`: go to the declaration (the definition on a server without
    /// declarations).
    Declaration,
    /// `gy`: go to the type definition.
    TypeDefinition,
    /// `gf`: open the file path under the cursor (the host resolves it).
    FileUnderCursor,
    /// `gx`: open the URL under the cursor with the OS opener (the host's).
    UrlUnderCursor,
    /// `gu{motion}` / `gU{motion}` / `g~{motion}`; doubled (`guu`) for
    /// lines.
    Case {
        case: Case,
        target: OpTarget,
        count: usize,
    },
    /// Visual `u` / `U` / `~` (and `gu` / `gU` / `g~`).
    CaseVisual(Case),
    /// `gv`: reselect the last visual selection.
    Reselect,
    /// `gi`: insert where insert mode was last left.
    InsertLast,
    /// `g;` (`older`) / `g,`: walk the changelist.
    ChangeJump {
        older: bool,
        count: usize,
    },
    /// `gl`: every diagnostic on the line in a float (the host's).
    DiagFloat,
    /// `gj` (`down`) / `gk`: `count` display rows in a wrapped buffer
    /// (the same motion `j` / `k` make there); logical rows without wrap.
    DisplayRow {
        down: bool,
        count: usize,
    },
    /// `]c` (`next`) / `[c`: the next / previous git hunk.
    HunkJump {
        next: bool,
    },
    /// `%`: the matching bracket, or the matching quote when the cursor
    /// is on one; `{n}%` goes to n percent of the file.
    Percent {
        count: Option<usize>,
    },
    /// `={motion}` / `==`: reindent the lines it covers.
    Reindent {
        target: OpTarget,
        count: usize,
    },
    /// Visual `=`.
    ReindentVisual,
    /// `gq{motion}` / `gqq`: reflow the lines to the text width.
    Format {
        target: OpTarget,
        count: usize,
    },
    /// Visual `gq`.
    FormatVisual,
}

/// The result of feeding one key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Consumed; waiting for more keys.
    Pending,
    /// A pending sequence was abandoned (Esc, or a key that fits nowhere).
    Cancelled,
    Run(Command),
}

/// An operator: one of edtui's, or a kludge one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnyOp {
    E(Operator),
    Comment,
    Surround,
    /// `=`.
    Reindent,
    /// `gq`.
    Format,
    /// `gu` / `gU` / `g~`.
    Case(Case),
}

impl AnyOp {
    fn doubled(self) -> char {
        match self {
            Self::E(op) => op.key(),
            Self::Comment => 'c',
            Self::Surround => 's',
            Self::Reindent => '=',
            Self::Format => 'q',
            Self::Case(c) => c.key(),
        }
    }
}

/// What a tag being typed (`<div>`) is for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum TagFor {
    Add(OpTarget, usize),
    Change(char),
    Visual,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Pending {
    #[default]
    None,
    G,
    Z,
    /// `[` (`false`) or `]` (`true`) waiting for its `z` / `d`.
    Bracket(bool),
    Find {
        forward: bool,
        till: bool,
    },
    Replace,
    Op(AnyOp),
    OpG(AnyOp),
    OpObject(AnyOp, bool),
    OpFind(AnyOp, bool, bool),
    /// `ys{target}` waiting for the wrap character.
    SurroundWith(OpTarget, usize),
    /// `cs` waiting for the old character, then the new one.
    SurroundOld,
    SurroundNew(char),
    /// `ds` waiting for its character.
    SurroundDel,
    /// Visual `S` waiting for its character.
    VisualSurround,
    /// A tag after `t` / `<`, up to `>` or Enter.
    Tag(TagFor, String),
    /// Visual `i` / `a` waiting for the object.
    VisualObject(bool),
    /// `"` waiting for the register.
    Register,
    /// `m` waiting for the mark.
    Mark,
    /// `'` (`false`) / `` ` `` (`true`) waiting for the mark.
    GotoMark(bool),
    /// `q` waiting for the register.
    MacroRec,
    /// `@` waiting for the register.
    MacroPlay,
}

/// Counts, operator-pending and the other multi-key forms.
#[derive(Clone, Debug, Default)]
pub struct VimKeys {
    count: Option<usize>,
    op_count: Option<usize>,
    pending: Pending,
    last_find: Option<Find>,
    /// The register a `"x` prefix named, for the command that follows.
    register: Option<char>,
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

/// Whether `c` may name a mark (`a-z A-Z`, and `'` / `` ` `` for the
/// position before the last jump).
fn is_mark(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '\'' || c == '`'
}

impl VimKeys {
    /// True while a count, operator, find, prefix or register waits for
    /// more keys.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.count.is_some() || self.pending != Pending::None || self.register.is_some()
    }

    /// True while `z` waits for its second key — the which-key level.
    #[must_use]
    pub fn z_pending(&self) -> bool {
        self.pending == Pending::Z
    }

    /// True while `g` waits for its second key: the which-key level.
    #[must_use]
    pub fn g_pending(&self) -> bool {
        self.pending == Pending::G
    }

    /// Drop anything pending.
    pub fn reset(&mut self) {
        self.count = None;
        self.op_count = None;
        self.pending = Pending::None;
        self.register = None;
    }

    /// The register a `"x` prefix named for the command just completed.
    /// A typed count with nothing else pending (`5` before a host chord:
    /// `5 <leader> =`), taken out of the grammar.
    pub fn take_count_only(&mut self) -> Option<usize> {
        if self.pending != Pending::None || self.register.is_some() {
            return None;
        }
        self.count.take()
    }

    /// True when only a count is pending.
    #[must_use]
    pub fn count_only_pending(&self) -> bool {
        self.count.is_some() && self.pending == Pending::None && self.register.is_none()
    }

    pub fn take_register(&mut self) -> Option<char> {
        self.register.take()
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

    /// The command an operator and a resolved target make. Surround
    /// still needs its character, so it goes pending.
    fn finish(&mut self, op: AnyOp, target: OpTarget, count: usize) -> Outcome {
        match (op, target) {
            (AnyOp::E(op), OpTarget::Edtui(target)) => Outcome::Run(Command::Operate { op, target, count }),
            (AnyOp::E(op), OpTarget::K { obj, around }) => Outcome::Run(Command::KOperate {
                op,
                obj,
                around,
                count,
            }),
            (AnyOp::Comment, target) => Outcome::Run(Command::Comment { target, count }),
            (AnyOp::Reindent, target) => Outcome::Run(Command::Reindent { target, count }),
            (AnyOp::Format, target) => Outcome::Run(Command::Format { target, count }),
            (AnyOp::Case(case), target) => Outcome::Run(Command::Case {
                case,
                target,
                count,
            }),
            (AnyOp::Surround, target) => {
                self.pending = Pending::SurroundWith(target, count);
                Outcome::Pending
            }
        }
    }

    /// A wrap character after `ys…` / `cs?` / visual `S`: `t` and `<` start
    /// a tag, anything else wraps as itself.
    fn wrap_char(&mut self, c: char, then: TagFor) -> Outcome {
        if c == 't' || c == '<' {
            self.pending = Pending::Tag(then, String::new());
            return Outcome::Pending;
        }
        self.run_wrap(then, Wrap::Char(c))
    }

    fn run_wrap(&mut self, then: TagFor, with: Wrap) -> Outcome {
        self.reset();
        Outcome::Run(match then {
            TagFor::Add(target, count) => Command::SurroundAdd { target, count, with },
            TagFor::Change(old) => Command::SurroundChange { old, new: with },
            TagFor::Visual => Command::SurroundVisual(with),
        })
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
                // `gc` keeps the count for its motion (`3gcc`, `gc3j`).
                match c {
                    Some('c') if visual => {
                        self.reset();
                        return Outcome::Run(Command::CommentVisual);
                    }
                    Some('c') => {
                        self.pending = Pending::Op(AnyOp::Comment);
                        return Outcome::Pending;
                    }
                    // `gq`: reflow (visual: the selection).
                    Some('q') if visual => {
                        self.reset();
                        return Outcome::Run(Command::FormatVisual);
                    }
                    Some('q') => {
                        self.pending = Pending::Op(AnyOp::Format);
                        return Outcome::Pending;
                    }
                    Some('r') if !visual => {
                        self.reset();
                        return Outcome::Run(Command::References);
                    }
                    // The go-to family and `gf` / `gx` (normal mode only:
                    // a visual `gd` cancels, harmlessly).
                    Some(ch @ ('d' | 'D' | 'y' | 'f' | 'x')) if !visual => {
                        self.reset();
                        return Outcome::Run(match ch {
                            'd' => Command::Definition,
                            'D' => Command::Declaration,
                            'y' => Command::TypeDefinition,
                            'f' => Command::FileUnderCursor,
                            _ => Command::UrlUnderCursor,
                        });
                    }
                    // `gu` / `gU` / `g~`: case operators (visual: the
                    // selection). Like `gc`, the count waits for the motion.
                    Some(ch @ ('u' | 'U' | '~')) => {
                        let case = Case::from_key(ch).unwrap_or(Case::Toggle);
                        if visual {
                            self.reset();
                            return Outcome::Run(Command::CaseVisual(case));
                        }
                        self.pending = Pending::Op(AnyOp::Case(case));
                        return Outcome::Pending;
                    }
                    Some('v') if !visual => {
                        self.reset();
                        return Outcome::Run(Command::Reselect);
                    }
                    Some('i') if !visual => {
                        self.reset();
                        return Outcome::Run(Command::InsertLast);
                    }
                    Some('l') if !visual => {
                        self.reset();
                        return Outcome::Run(Command::DiagFloat);
                    }
                    Some(ch @ (';' | ',')) if !visual => {
                        let count = self.total();
                        self.reset();
                        return Outcome::Run(Command::ChangeJump {
                            older: ch == ';',
                            count,
                        });
                    }
                    _ => {}
                }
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
                    Some(ch @ ('j' | 'k')) => Outcome::Run(Command::DisplayRow {
                        down: ch == 'j',
                        count: n,
                    }),
                    _ => {
                        self.reset();
                        Outcome::Cancelled
                    }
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
                    Some('d') => Outcome::Run(Command::DiagJump { next: end }),
                    Some('c') => Outcome::Run(Command::HunkJump { next: end }),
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
                // `gqgq` is `gqq`, `gugu` `guu`, `gUgU` `gUU`, `g~g~` `g~~`.
                if matches!(op, AnyOp::Format | AnyOp::Case(_)) && c == Some(op.doubled()) {
                    let n = self.total();
                    return self.finish(op, OpTarget::Edtui(Target::Lines), n);
                }
                let explicit = self.count.is_some() || self.op_count.is_some();
                let n = self.total();
                let motion = match c {
                    Some('g') if explicit => Motion::GotoLine(n),
                    Some('g') => Motion::FirstRow,
                    Some('e') => Motion::WordEndBackward { big: false },
                    Some('E') => Motion::WordEndBackward { big: true },
                    _ => {
                        self.reset();
                        return Outcome::Cancelled;
                    }
                };
                let count = if matches!(motion, Motion::GotoLine(_) | Motion::FirstRow) {
                    1
                } else {
                    n
                };
                self.finish(op, OpTarget::Edtui(Target::Motion(motion)), count)
            }
            Pending::OpObject(op, around) => {
                let n = self.total();
                if let Some(obj) = c.and_then(KObject::from_key) {
                    return self.finish(op, OpTarget::K { obj, around }, n);
                }
                match c.and_then(TextObject::from_key) {
                    Some(object) => self.finish(op, OpTarget::Edtui(Target::Object { object, around }), n),
                    None => {
                        self.reset();
                        Outcome::Cancelled
                    }
                }
            }
            Pending::OpFind(op, forward, till) => match c {
                Some(ch) => {
                    let f = self.find(forward, till, ch);
                    let n = self.total();
                    self.finish(op, OpTarget::Edtui(Target::Motion(Motion::Find(f))), n)
                }
                None => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
            Pending::SurroundWith(target, count) => match c {
                Some(ch) => self.wrap_char(ch, TagFor::Add(target, count)),
                None => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
            Pending::SurroundOld => match c {
                Some(ch) => {
                    self.pending = Pending::SurroundNew(ch);
                    Outcome::Pending
                }
                None => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
            Pending::SurroundNew(old) => match c {
                Some(ch) => self.wrap_char(ch, TagFor::Change(old)),
                None => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
            Pending::SurroundDel => {
                self.reset();
                match c {
                    Some(ch) => Outcome::Run(Command::SurroundDelete(ch)),
                    None => Outcome::Cancelled,
                }
            }
            Pending::VisualSurround => match c {
                Some(ch) => self.wrap_char(ch, TagFor::Visual),
                None => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
            Pending::Tag(then, mut buf) => match (key.code, c) {
                (KeyCode::Enter, _) | (_, Some('>')) => self.run_wrap(then, Wrap::Tag(buf)),
                (KeyCode::Backspace, _) => {
                    buf.pop();
                    self.pending = Pending::Tag(then, buf);
                    Outcome::Pending
                }
                (_, Some(ch)) => {
                    buf.push(ch);
                    self.pending = Pending::Tag(then, buf);
                    Outcome::Pending
                }
                _ => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
            Pending::VisualObject(around) => {
                self.reset();
                if let Some(obj) = c.and_then(KObject::from_key) {
                    return Outcome::Run(Command::SelectK { obj, around });
                }
                match c.and_then(TextObject::from_key) {
                    Some(object) => Outcome::Run(Command::SelectObject { object, around }),
                    None => Outcome::Cancelled,
                }
            }
            Pending::Register => match c {
                Some(ch) if crate::registers::is_register(ch) => {
                    self.register = if ch == '"' { None } else { Some(ch) };
                    // `""` is the unnamed register: nothing left pending.
                    if self.register.is_some() {
                        Outcome::Pending
                    } else {
                        Outcome::Cancelled
                    }
                }
                _ => {
                    self.reset();
                    Outcome::Cancelled
                }
            },
            Pending::Mark => {
                self.reset();
                match c {
                    Some(ch) if ch.is_ascii_alphabetic() => Outcome::Run(Command::Mark(ch)),
                    _ => Outcome::Cancelled,
                }
            }
            Pending::GotoMark(exact) => {
                self.reset();
                match c {
                    Some(ch) if is_mark(ch) => Outcome::Run(Command::GotoMark { mark: ch, exact }),
                    _ => Outcome::Cancelled,
                }
            }
            Pending::MacroRec => {
                self.reset();
                match c {
                    Some(ch) if ch.is_ascii_alphabetic() => Outcome::Run(Command::MacroStart(ch)),
                    _ => Outcome::Cancelled,
                }
            }
            Pending::MacroPlay => match c {
                Some(ch) if ch.is_ascii_alphabetic() || ch == '@' => {
                    let n = self.total();
                    self.reset();
                    Outcome::Run(Command::MacroPlay { reg: ch, count: n })
                }
                _ => {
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
            Some('"') => {
                self.pending = Pending::Register;
                Outcome::Pending
            }
            Some('%') if !visual => {
                let count = self.count.is_some().then(|| self.total());
                self.reset();
                Outcome::Run(Command::Percent { count })
            }
            // `=`: reindent (`==` the line, `=ip`, `3==`); visual `=`.
            Some('=') if visual => {
                self.reset();
                Outcome::Run(Command::ReindentVisual)
            }
            Some('=') => {
                self.pending = Pending::Op(AnyOp::Reindent);
                Outcome::Pending
            }
            Some(ch @ ('i' | 'a')) if visual => {
                self.count = None;
                self.pending = Pending::VisualObject(ch == 'a');
                Outcome::Pending
            }
            // Visual `u` / `U` / `~`: the selection's case.
            Some(ch @ ('u' | 'U' | '~')) if visual => {
                self.reset();
                Outcome::Run(Command::CaseVisual(
                    Case::from_key(ch).unwrap_or(Case::Toggle),
                ))
            }
            Some('S') if visual => {
                self.count = None;
                self.pending = Pending::VisualSurround;
                Outcome::Pending
            }
            Some('m') if !visual => {
                self.count = None;
                self.pending = Pending::Mark;
                Outcome::Pending
            }
            Some(ch @ ('\'' | '`')) if !visual => {
                self.count = None;
                self.pending = Pending::GotoMark(ch == '`');
                Outcome::Pending
            }
            Some('q') if !visual => {
                self.count = None;
                self.pending = Pending::MacroRec;
                Outcome::Pending
            }
            Some('@') if !visual => {
                self.pending = Pending::MacroPlay;
                Outcome::Pending
            }
            Some('r') if !visual => {
                self.pending = Pending::Replace;
                Outcome::Pending
            }
            Some(ch @ ('d' | 'c' | 'y' | '>' | '<')) if !visual => {
                if let Some(op) = Operator::from_key(ch) {
                    self.pending = Pending::Op(AnyOp::E(op));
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

    fn feed_operator(&mut self, op: AnyOp, key: &KeyEvent, c: Option<char>) -> Outcome {
        if let Some(d @ '0'..='9') = c
            && (d != '0' || self.op_count.is_some())
        {
            push_digit(&mut self.op_count, d);
            self.pending = Pending::Op(op);
            return Outcome::Pending;
        }
        // vim-surround hangs off the edtui operators: `ys`, `cs`, `ds`.
        if c == Some('s') {
            match op {
                AnyOp::E(Operator::Yank) => {
                    self.pending = Pending::Op(AnyOp::Surround);
                    return Outcome::Pending;
                }
                AnyOp::E(Operator::Change) => {
                    self.pending = Pending::SurroundOld;
                    return Outcome::Pending;
                }
                AnyOp::E(Operator::Delete) => {
                    self.pending = Pending::SurroundDel;
                    return Outcome::Pending;
                }
                _ => {}
            }
        }
        match c {
            Some(ch) if ch == op.doubled() || (ch == '_' && matches!(op, AnyOp::E(_))) => {
                let n = self.total();
                return self.finish(op, OpTarget::Edtui(Target::Lines), n);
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
                    Some(m) => self.finish(op, OpTarget::Edtui(Target::Motion(m)), n),
                    None => {
                        self.reset();
                        Outcome::Cancelled
                    }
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
                return self.finish(op, OpTarget::Edtui(Target::Motion(motion)), 1);
            }
            _ => {}
        }
        match motion_for(key, c) {
            Some(m) => {
                let n = self.total();
                self.finish(op, OpTarget::Edtui(Target::Motion(m)), n)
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
                // Macros (`q` `@`) and marks aren't changes `.` repeats.
                || matches!(plain_char(k), Some('u' | 'U' | '.' | ':' | 'q' | '@' | 'm'))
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

    /// The `g` keys the user asked for (`gd` did nothing before 5.13: the
    /// `g` level cancelled every key it did not know).
    #[test]
    fn g_maps_the_goto_family_files_urls_and_case() {
        let last = |s: &str, visual: bool| {
            let mut v = VimKeys::default();
            let out: Vec<Outcome> = s.chars().map(|c| v.feed(&k(c), visual)).collect();
            assert!(!v.is_pending(), "{s} left something pending");
            out.last().cloned().unwrap()
        };
        assert_eq!(last("gd", false), Outcome::Run(Command::Definition));
        assert_eq!(last("gD", false), Outcome::Run(Command::Declaration));
        assert_eq!(last("gy", false), Outcome::Run(Command::TypeDefinition));
        assert_eq!(last("gf", false), Outcome::Run(Command::FileUnderCursor));
        assert_eq!(last("gx", false), Outcome::Run(Command::UrlUnderCursor));
        // A count before `gd` is dropped, not left pending.
        assert_eq!(last("3gd", false), Outcome::Run(Command::Definition));
        let lines = OpTarget::Edtui(Target::Lines);
        let word = OpTarget::Edtui(Target::Motion(Motion::WordForward { big: false }));
        for (keys, case, target, count) in [
            ("guu", Case::Lower, lines, 1),
            ("gugu", Case::Lower, lines, 1),
            ("gUU", Case::Upper, lines, 1),
            ("gUgU", Case::Upper, lines, 1),
            ("g~~", Case::Toggle, lines, 1),
            ("g~g~", Case::Toggle, lines, 1),
            ("3gUU", Case::Upper, lines, 3),
            ("gUw", Case::Upper, word, 1),
            ("gU3w", Case::Upper, word, 3),
            ("2gu3w", Case::Lower, word, 6),
            ("g~w", Case::Toggle, word, 1),
        ] {
            assert_eq!(
                last(keys, false),
                Outcome::Run(Command::Case {
                    case,
                    target,
                    count
                }),
                "{keys}"
            );
        }
        assert_eq!(
            last("gUiw", false),
            Outcome::Run(Command::Case {
                case: Case::Upper,
                target: OpTarget::Edtui(Target::Object {
                    object: TextObject::from_key('w').unwrap(),
                    around: false
                }),
                count: 1
            })
        );
        assert_eq!(
            last("guip", false),
            Outcome::Run(Command::Case {
                case: Case::Lower,
                target: OpTarget::K {
                    obj: KObject::from_key('p').unwrap(),
                    around: false
                },
                count: 1
            })
        );
        // Visual: `u` / `U` / `~` and `gu` / `gU` / `g~` case the
        // selection; `gd` and friends cancel, nothing else happens.
        for (keys, case) in [
            ("u", Case::Lower),
            ("U", Case::Upper),
            ("~", Case::Toggle),
            ("gu", Case::Lower),
            ("gU", Case::Upper),
            ("g~", Case::Toggle),
        ] {
            assert_eq!(
                last(keys, true),
                Outcome::Run(Command::CaseVisual(case)),
                "v {keys}"
            );
        }
        for keys in ["gd", "gD", "gy", "gf", "gx"] {
            assert_eq!(last(keys, true), Outcome::Cancelled, "visual {keys}");
        }
        // The which-key list names every `g` key the grammar runs.
        for key in G_KEYS {
            let mut v = VimKeys::default();
            v.feed(&k('g'), false);
            assert!(v.g_pending());
            let c = key.chars().next().unwrap();
            assert_ne!(v.feed(&k(c), false), Outcome::Cancelled, "g{key}");
        }
    }

    #[test]
    fn case_applies_per_char() {
        assert_eq!(Case::Upper.apply('a'), 'A');
        assert_eq!(Case::Lower.apply('A'), 'a');
        assert_eq!(Case::Toggle.apply('a'), 'A');
        assert_eq!(Case::Toggle.apply('A'), 'a');
        assert_eq!(Case::Upper.apply('1'), '1');
        assert_eq!(Case::Upper.apply('\u{df}'), 'S', "one char out");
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
