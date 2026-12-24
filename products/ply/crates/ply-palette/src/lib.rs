//! The `:` command palette buffer and ply's action vocabulary.
//!
//! `Action` is the single list of things a user can ask ply to do. Key
//! bindings map chords to actions, the palette parses typed names into
//! actions, and the GUI runs them — so anything bindable is also typeable
//! and vice versa.

use ply_protocol::{FocusMove, SplitDir};

#[derive(Debug, Default, Clone)]
pub struct Palette {
    buffer: String,
    cursor: usize, // byte index
}

impl Palette {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(&self) -> &str {
        &self.buffer
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn cursor_col(&self) -> usize {
        self.buffer[..self.cursor].chars().count()
    }

    pub fn insert_char(&mut self, c: char) {
        if c == '\n' || c == '\r' {
            return;
        }
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        self.buffer.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let prev = self.buffer[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.buffer.replace_range(prev..self.cursor, "");
        self.cursor = prev;
        true
    }

    pub fn move_left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        self.cursor = self.buffer[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
    }

    pub fn move_right(&mut self) {
        if self.cursor >= self.buffer.len() {
            return;
        }
        let rest = &self.buffer[self.cursor..];
        let step = rest.chars().next().map(|c| c.len_utf8()).unwrap_or(0);
        self.cursor = (self.cursor + step).min(self.buffer.len());
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.buffer.len();
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
        self.cursor = 0;
    }

    pub fn submit(&self) -> Result<Action, ParseError> {
        parse(self.buffer.trim())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl From<Direction> for FocusMove {
    fn from(d: Direction) -> Self {
        match d {
            Direction::Left => FocusMove::Left,
            Direction::Right => FocusMove::Right,
            Direction::Up => FocusMove::Up,
            Direction::Down => FocusMove::Down,
        }
    }
}

/// Everything a key binding or a palette line can ask for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Action {
    SplitRight,
    SplitDown,
    /// Split along the pane's longer side.
    NewPane,
    ClosePane,
    Focus(Direction),
    FocusNext,
    Resize(Direction),
    ResizeGrow,
    ResizeShrink,
    RenamePane,
    RenameSession(String),
    NewSession(String),
    CopyMode,
    WhichKey,
    Palette,
    Files,
    Ripgrep,
    Sessions,
    ToggleDecorations,
    ToggleMaximize,
    ToggleFullscreen,
    ClearAllSessions,
    AiRight,
    AiDown,
    Help,
    Copy,
    Paste,
    Quit,
    ScrollUp,
    ScrollDown,
    ScrollPageUp,
    ScrollPageDown,
    ScrollHalfUp,
    ScrollHalfDown,
    ScrollBottom,
    /// Enter a key mode (`"normal"` leaves any mode).
    Mode(String),
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    GoToTab(u8),
    RenameTab,
    /// `rename tab <name>` — rename the active window.
    SetTabName(String),
    ToggleSync,
    Zoom,
    BreakPane,
    /// Open the move-pane picker to choose where the focused pane goes.
    MovePaneTo,
    MoveTab(Direction),
    /// Swap the focused pane with its neighbour (`None` = next in order).
    MovePane(Option<Direction>),
    /// Show / hide the floating layer.
    ToggleFloating,
    /// Float the focused tiled pane, or embed a floating one.
    FloatPane,
    NewFloatingPane,
    MoveFloat(Direction),
    ResizeFloatGrow,
    ResizeFloatShrink,
    /// Scroll so the previous / next shell prompt is at the top (OSC 133).
    PromptPrev,
    PromptNext,
    /// Copy the last command's output to the clipboard (OSC 133).
    CopyLastOutput,
    /// Open the AI pane below, asked to correct the last failed command
    /// (its line, exit status and output, from OSC 133).
    FixLast,
    /// Picker over the shell history the daemon keeps from every pane:
    /// Enter types the command at the focused pane's prompt.
    History,
    /// Picker over the directories commands ran in, by frecency: Enter
    /// `cd`s the focused pane there.
    Dirs,
    /// Forget the shell history (on disk and not yet saved).
    ClearHistory,
    /// Incremental search through scrollback.
    Search,
    /// Switch the colour theme live (`theme dracula`, a Ghostty theme
    /// name, or a path to a Ghostty theme file).
    Theme(String),
    /// Rearrange the window's tiles: a preset name or `next`.
    Layout(String),
    /// Theme picker overlay with live preview.
    Themes,
    /// Open a diff viewer pane: `diff`, `diff staged`, `diff <rev>`,
    /// `diff a b`, `diff x.patch`.
    Diff(Vec<String>),
    /// Stack the focused pane with its sibling, or split it back out.
    StackPane,
    NewStackedPane,
    StackNext,
    StackPrev,
    /// dwm's zoom: the focused pane becomes the master (first) pane.
    Promote,
    /// dwm's incnmaster: `masters +` / `masters -` grow or shrink the
    /// tab's master column by that many panes.
    Masters(i32),
    /// `notify on` / `notify off`: marks on tabs and sessions, and
    /// desktop notices, for what finishes where you aren't looking.
    /// Saved to config.toml (`[notify] enabled`).
    Notify(bool),
    /// `last notice`: go to the pane of the newest notice this window
    /// showed; again, the one before, back through the last few.
    LastNotice,
    /// `peek`: look at another pane of the session, and send it one
    /// line, without leaving this one. Bare, the picker of panes; `peek
    /// <tab name>`, that tab's pane at once.
    Peek(Option<String>),
    /// `peek newest`: peek at the pane with the newest mark (finished,
    /// failed, asking), the one most likely waiting for you.
    PeekNewest,
    Nop,
    /// `restart` — explains what `restart now` does, and does nothing.
    Restart,
    /// `restart now` — quit the window, stop the daemon (every shell
    /// ends; layout and scrollback are saved) and open plyterm again.
    RestartNow,
    /// `upgrade` — switch the running daemon onto the plyd installed on
    /// disk, in place: every shell keeps running. Safe by construction,
    /// so one word does it; "already current" if nothing new is there.
    Upgrade,
    /// Font picker overlay: every installed monospace family, previewed
    /// live on the whole window.
    Fonts,
    /// Switch the font family live (`font JetBrains Mono`).
    Font(String),
    /// Change the font size live.
    FontSize(FontSize),
    /// `unlock` — what `ply store unlock` does: read the state key again,
    /// letting the keychain ask, so saved sessions come back.
    Unlock,
    /// `restart anyway` — `restart now` without first checking that the
    /// daemon it starts can read the state key.
    RestartAnyway,
    /// `inspect` — the focused pane's terminal state from plyd and every
    /// window, differences flagged, onto the clipboard (`ply inspect`).
    /// Touches nothing in the pane.
    InspectPane,
    /// `probe keys` — the next keys are shown (modifiers, the bytes they
    /// would send, the encoding) instead of being sent. Esc ends it.
    ProbeKeys,
    /// `attach <host>[:<session>]` — open a window on another computer's
    /// plyd, over ssh (`ply attach --host`). `remote`'s older spelling.
    Attach(String),
    /// `remote <host> [<session>]` — a new window on another computer's
    /// session, over ssh, as `ply attach --host` opens one; bare `remote`,
    /// the picker of hosts (`[remote] hosts`, then `~/.ssh/config`).
    Remote(Option<String>),
}

/// What `font size …` asked for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FontSize {
    /// A size in tenths of a point: `font size 13.5` is `Set(135)`.
    Set(u32),
    /// Points up or down from the current size: `font size +1`, `font
    /// smaller`.
    Step(i32),
    /// Back to the config file's size.
    Reset,
}

impl Action {
    /// Short human label for the which-key sheet and help.
    pub fn label(&self) -> String {
        use Action::*;
        match self {
            SplitRight => "split →".into(),
            SplitDown => "split ↓".into(),
            NewPane => "new pane".into(),
            ClosePane => "close pane".into(),
            Focus(d) => format!("focus {}", dir_word(*d)),
            FocusNext => "next pane".into(),
            Resize(d) => format!("resize {}", dir_word(*d)),
            ResizeGrow => "grow".into(),
            ResizeShrink => "shrink".into(),
            RenamePane => "rename pane".into(),
            RenameSession(_) => "rename session".into(),
            NewSession(_) => "new session".into(),
            CopyMode => "copy mode".into(),
            WhichKey => "show keys".into(),
            Palette => "command palette".into(),
            Files => "open file".into(),
            Ripgrep => "ripgrep".into(),
            Sessions => "sessions".into(),
            ToggleDecorations => "toggle borders".into(),
            ToggleMaximize => "toggle maximize".into(),
            ToggleFullscreen => "toggle fullscreen".into(),
            ClearAllSessions => "clear all sessions".into(),
            AiRight => "AI split →".into(),
            AiDown => "AI split ↓".into(),
            Help => "full help".into(),
            Copy => "copy".into(),
            Paste => "paste".into(),
            Quit => "quit".into(),
            ScrollUp => "scroll up".into(),
            ScrollDown => "scroll down".into(),
            ScrollPageUp => "page up".into(),
            ScrollPageDown => "page down".into(),
            ScrollHalfUp => "half page up".into(),
            ScrollHalfDown => "half page down".into(),
            ScrollBottom => "to bottom".into(),
            Mode(m) if m == "normal" => "back".into(),
            Mode(m) => format!("{m} mode"),
            NewTab => "new tab".into(),
            CloseTab => "close tab".into(),
            NextTab => "next tab".into(),
            PrevTab => "prev tab".into(),
            GoToTab(n) => format!("tab {n}"),
            RenameTab => "rename tab".into(),
            SetTabName(_) => "rename tab".into(),
            ToggleSync => "sync input".into(),
            Zoom => "zoom".into(),
            BreakPane => "break pane to tab".into(),
            MovePaneTo => "move pane to…".into(),
            MoveTab(d) => format!("move tab {}", dir_word(*d)),
            MovePane(Some(d)) => format!("move pane {}", dir_word(*d)),
            MovePane(None) => "move pane".into(),
            ToggleFloating => "floating panes".into(),
            FloatPane => "float / embed".into(),
            NewFloatingPane => "new floating pane".into(),
            MoveFloat(d) => format!("move float {}", dir_word(*d)),
            ResizeFloatGrow => "grow float".into(),
            ResizeFloatShrink => "shrink float".into(),
            PromptPrev => "previous prompt".into(),
            PromptNext => "next prompt".into(),
            CopyLastOutput => "copy last output".into(),
            FixLast => "fix last command".into(),
            History => "command history".into(),
            Dirs => "recent directories".into(),
            ClearHistory => "clear history".into(),
            Search => "search scrollback".into(),
            Theme(_) => "theme".into(),
            Layout(n) => format!("layout {n}"),
            Themes => "theme picker".into(),
            Diff(a) if a.is_empty() => "diff".into(),
            Diff(a) => format!("diff {}", a.join(" ")),
            StackPane => "stack / unstack".into(),
            NewStackedPane => "new stacked pane".into(),
            StackNext => "stack next".into(),
            StackPrev => "stack prev".into(),
            Promote => "promote to master".into(),
            Masters(d) if *d > 0 => "more master panes".into(),
            Masters(_) => "fewer master panes".into(),
            Fonts => "font picker".into(),
            Font(_) => "font".into(),
            FontSize(self::FontSize::Set(t)) => format!("font size {}", *t as f32 / 10.0),
            FontSize(self::FontSize::Step(d)) if *d > 0 => "font bigger".into(),
            FontSize(self::FontSize::Step(_)) => "font smaller".into(),
            FontSize(self::FontSize::Reset) => "font reset".into(),
            Notify(true) => "notices on".into(),
            Notify(false) => "notices off".into(),
            LastNotice => "go to the last notice's pane".into(),
            Peek(None) => "peek at a pane (pick one)".into(),
            Peek(Some(t)) => format!("peek at tab {t}"),
            PeekNewest => "peek at the pane with the newest mark".into(),
            Nop => "nothing".into(),
            Restart => "restart (explain)".into(),
            RestartNow => "restart plyterm and its shells".into(),
            Upgrade => "upgrade the daemon (shells keep running)".into(),
            Unlock => "unlock saved sessions".into(),
            RestartAnyway => "restart without the key check".into(),
            InspectPane => "inspect pane state (to clipboard)".into(),
            ProbeKeys => "probe keys (show, don't send)".into(),
            Attach(t) => format!("attach {t}"),
            Remote(None) => "a window on another computer (pick the host)".into(),
            Remote(Some(t)) => format!("remote {t}"),
        }
    }
}

fn dir_word(d: Direction) -> &'static str {
    match d {
        Direction::Left => "left",
        Direction::Right => "right",
        Direction::Up => "up",
        Direction::Down => "down",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("empty input")]
    Empty,
    #[error("unknown command: {0}")]
    Unknown(String),
    #[error("usage: focus left|right|up|down|next (or h|j|k|l)")]
    BadFocus,
    #[error("usage: resize left|right|up|down|grow|shrink")]
    BadResize,
    #[error(
        "usage: layout even-horizontal|even-vertical|main-vertical|main-horizontal|tiled|next|master"
    )]
    BadLayout,
    #[error("usage: rename <new-session-name> | rename pane | rename tab")]
    BadRename,
    #[error("usage: masters + | masters - | masters +2 (dwm tiling only)")]
    BadMasters,
    #[error("usage: new <session-name> | new pane | new tab")]
    BadNew,
    #[error("usage: tab <1-9> | tab next|prev|new|close")]
    BadTab,
    #[error("usage: mode <name>")]
    BadMode,
    #[error("usage: scroll up|down|page-up|page-down|half-up|half-down|bottom")]
    BadScroll,
    #[error("usage: font size <points> | font size +1 | font size -1 | font bigger|smaller|reset")]
    BadFontSize,
    #[error("usage: notify on | notify off")]
    BadNotify,
    #[error("usage: attach <host>[:<session>]")]
    BadAttach,
}

/// The step after `masters`: `+`, `-`, `+2`, `-1`, `more`, `fewer`. Read
/// from the raw line, as `font size -1` is, because the word split
/// drops the `-`. Only steps — a bare count is likely a typo for one.
fn masters_arg(input: &str, verb: &str) -> Result<i32, ParseError> {
    let lowered = input.to_ascii_lowercase();
    let at = lowered.find(verb).ok_or(ParseError::BadMasters)?;
    let rest = lowered[at + verb.len()..].trim();
    match rest {
        "+" | "more" | "inc" => Ok(1),
        "-" | "fewer" | "less" | "dec" => Ok(-1),
        _ if rest.starts_with('+') || rest.starts_with('-') => rest
            .parse::<i32>()
            .ok()
            .filter(|d| *d != 0)
            .ok_or(ParseError::BadMasters),
        _ => Err(ParseError::BadMasters),
    }
}

fn dir_arg(s: &str) -> Option<Direction> {
    match s {
        "left" | "h" => Some(Direction::Left),
        "right" | "l" => Some(Direction::Right),
        "up" | "k" => Some(Direction::Up),
        "down" | "j" => Some(Direction::Down),
        _ => None,
    }
}

/// The input after its first `words` words, as the user typed it. Verbs
/// are matched on a lowered, `-`-split copy, but a name is the user's:
/// taking it from those tokens lowercased `My-Work` to `my`, `work` and
/// refused anything with a space.
/// The number after `font size`, read from the raw line because the word
/// split drops the `-` that makes it a step down.
fn font_size_arg(input: &str) -> Result<FontSize, ParseError> {
    let at = input
        .to_ascii_lowercase()
        .find("size")
        .ok_or(ParseError::BadFontSize)?;
    let rest = input[at + "size".len()..].trim();
    let (sign, num) = match rest.chars().next() {
        Some('+') => (1, &rest[1..]),
        Some('-') => (-1, &rest[1..]),
        _ => (0, rest),
    };
    let n: f32 = num.trim().parse().map_err(|_| ParseError::BadFontSize)?;
    if !(n > 0.0 && n <= 200.0) {
        return Err(ParseError::BadFontSize);
    }
    Ok(if sign == 0 {
        FontSize::Set((n * 10.0).round() as u32)
    } else {
        FontSize::Step(sign * n.round() as i32)
    })
}

fn tail(input: &str, words: usize) -> String {
    let is_sep = |c: char| c.is_whitespace() || c == '-';
    let mut rest = input.trim();
    for _ in 0..words {
        rest = rest.trim_start_matches(is_sep);
        rest = &rest[rest.find(is_sep).unwrap_or(rest.len())..];
    }
    // `rename-tab-foo` joins the verb with a hyphen; `rename tab -foo`
    // names the tab `-foo`.
    match rest.strip_prefix('-') {
        Some(r) => r.trim().to_string(),
        None => rest.trim().to_string(),
    }
}

/// Parse a palette line / key-binding action name. Case-insensitive;
/// words separated by whitespace or `-`. Name arguments (sessions, tabs,
/// themes) keep their case, hyphens and spaces.
pub fn parse(input: &str) -> Result<Action, ParseError> {
    let lowered = input.trim().to_ascii_lowercase();
    if lowered.is_empty() {
        return Err(ParseError::Empty);
    }
    let parts: Vec<&str> = lowered
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|s| !s.is_empty())
        .collect();
    use Action::*;
    Ok(match parts.as_slice() {
        ["sp"] | ["split"] | ["split", "down"] | ["hsplit"] => SplitDown,
        ["vsp"] | ["vsplit"] | ["split", "right"] => SplitRight,
        ["new", "pane"] | ["pane", "new"] => NewPane,
        ["close"] | ["close", "pane"] | ["x"] | ["q"] => ClosePane,
        ["quit"] | ["exit"] => Quit,
        // Restarting ends every shell, so the bare word only explains;
        // it takes the second word to mean it.
        ["restart"] => Restart,
        ["restart", "now"] => RestartNow,
        ["restart", "anyway"] => RestartAnyway,
        ["unlock"] | ["store", "unlock"] | ["unlock", "sessions"] => Unlock,
        ["upgrade"] => Upgrade,
        ["inspect"] | ["inspect", "pane"] | ["pane", "state"] => InspectPane,
        ["probe"] | ["probe", "keys"] | ["key", "probe"] | ["keys", "probe"] => ProbeKeys,
        ["focus"] => return Err(ParseError::BadFocus),
        ["focus", "next"] | ["next", "pane"] => FocusNext,
        ["focus", arg] => Focus(dir_arg(arg).ok_or(ParseError::BadFocus)?),
        ["resize"] => return Err(ParseError::BadResize),
        ["resize", "grow"] | ["grow"] | ["resize", "+"] | ["resize", "="] => ResizeGrow,
        ["resize", "shrink"] | ["shrink"] | ["resize", "_"] => ResizeShrink,
        ["resize", arg] => Resize(dir_arg(arg).ok_or(ParseError::BadResize)?),
        ["rename"] => return Err(ParseError::BadRename),
        ["rename", "pane"] => RenamePane,
        ["rename", "tab"] => RenameTab,
        ["rename", "tab", _, ..] => SetTabName(tail(input, 2)),
        ["rename", "pane", ..] => return Err(ParseError::BadRename),
        ["rename", "session", _, ..] => RenameSession(tail(input, 2)),
        ["rename", ..] => RenameSession(tail(input, 1)),
        ["sessions"] | ["session", "picker"] => Sessions,
        ["new"] | ["session"] => return Err(ParseError::BadNew),
        ["new", "tab"] | ["tab", "new"] => NewTab,
        ["floating"] | ["toggle", "floating"] | ["floats"] => ToggleFloating,
        ["float"] | ["embed"] | ["toggle", "float"] | ["float", "pane"] => FloatPane,
        ["new", "floating", "pane"] | ["new", "float"] | ["float", "new"] => NewFloatingPane,
        ["diff", rest @ ..] => Diff(rest.iter().map(|s| s.to_string()).collect()),
        ["stack"] | ["unstack"] | ["stack", "pane"] | ["toggle", "stack"] => StackPane,
        ["new", "stacked", "pane"] | ["stacked"] | ["stack", "new"] => NewStackedPane,
        ["stack", "next"] | ["stack", "down"] => StackNext,
        ["stack", "prev"] | ["stack", "previous"] | ["stack", "up"] => StackPrev,
        ["promote"] | ["promote", "pane"] | ["master"] | ["to", "master"] | ["make", "master"] => {
            Promote
        }
        ["more", "masters"] => Masters(1),
        ["fewer", "masters"] | ["less", "masters"] => Masters(-1),
        [verb @ ("masters" | "nmaster"), ..] => Masters(masters_arg(input, verb)?),
        ["move", "float", arg] => MoveFloat(dir_arg(arg).ok_or(ParseError::BadFocus)?),
        ["resize", "float", "grow"] | ["grow", "float"] => ResizeFloatGrow,
        ["resize", "float", "shrink"] | ["shrink", "float"] => ResizeFloatShrink,
        ["new", "session", _, ..] => NewSession(tail(input, 2)),
        // A typo'd `new tab x` should not quietly make a session "tab x".
        ["new", "pane" | "tab" | "float" | "floating" | "stacked", ..] => {
            return Err(ParseError::BadNew);
        }
        ["new", ..] | ["session", ..] => NewSession(tail(input, 1)),
        ["copy", "mode"] | ["copymode"] => CopyMode,
        ["keys"] | ["hints"] | ["which", "key"] | ["whichkey"] => WhichKey,
        ["palette"] | ["command", "palette"] => Palette,
        ["files"] | ["open"] | ["file", "picker"] | ["open", "file"] => Files,
        ["ripgrep"] | ["rg"] | ["grep"] => Ripgrep,
        ["decorations"] | ["toggle", "decorations"] | ["borders"] | ["toggle", "borders"] => {
            ToggleDecorations
        }
        ["maximize"] | ["toggle", "maximize"] | ["maximise"] => ToggleMaximize,
        ["fullscreen"] | ["toggle", "fullscreen"] | ["full", "screen"] => ToggleFullscreen,
        ["clear", "all", "sessions"] | ["clear", "sessions"] => ClearAllSessions,
        ["ai"] | ["ai", "right"] => AiRight,
        ["ai", "down"] => AiDown,
        ["help"] => Help,
        ["copy"] => Copy,
        ["paste"] => Paste,
        ["scroll"] => return Err(ParseError::BadScroll),
        ["scroll", "up"] => ScrollUp,
        ["scroll", "down"] => ScrollDown,
        ["scroll", "page", "up"] | ["page", "up"] | ["pageup"] => ScrollPageUp,
        ["scroll", "page", "down"] | ["page", "down"] | ["pagedown"] => ScrollPageDown,
        ["scroll", "half", "up"] | ["half", "up"] => ScrollHalfUp,
        ["scroll", "half", "down"] | ["half", "down"] => ScrollHalfDown,
        ["scroll", "bottom"] | ["bottom"] => ScrollBottom,
        ["mode"] => return Err(ParseError::BadMode),
        ["normal"] => Mode("normal".into()),
        // Mode names are config keys, conventionally lowercase: keep the
        // case-folding, but not the hyphen split.
        ["mode", ..] => Mode(tail(&lowered, 1)),
        ["close", "tab"] | ["tab", "close"] => CloseTab,
        ["next", "tab"] | ["tab", "next"] => NextTab,
        ["prev", "tab"] | ["previous", "tab"] | ["tab", "prev"] | ["tab", "previous"] => PrevTab,
        ["tab"] => return Err(ParseError::BadTab),
        ["tab", n] => GoToTab(
            n.parse::<u8>()
                .ok()
                .filter(|n| (1..=9).contains(n))
                .ok_or(ParseError::BadTab)?,
        ),
        ["sync"] | ["toggle", "sync"] | ["sync", "input"] => ToggleSync,
        ["zoom"] | ["toggle", "zoom"] => Zoom,
        ["break", "pane"] => BreakPane,
        ["move", "pane", "to"] | ["send", "pane"] | ["move", "pane", "to", "session"] => MovePaneTo,
        ["move", "tab", arg] => MoveTab(dir_arg(arg).ok_or(ParseError::BadTab)?),
        ["move", "pane"] | ["swap", "pane"] | ["swap"] => MovePane(None),
        ["move", "pane", arg] | ["swap", "pane", arg] => {
            MovePane(Some(dir_arg(arg).ok_or(ParseError::BadFocus)?))
        }
        ["prompt", "prev"] | ["prompt", "previous"] | ["prev", "prompt"] => PromptPrev,
        ["prompt", "next"] | ["next", "prompt"] => PromptNext,
        ["copy", "output"] | ["copy", "last", "output"] => CopyLastOutput,
        ["fix"] | ["fix", "last"] | ["fix", "last", "command"] => FixLast,
        ["history"] | ["hist"] => History,
        ["dirs"] | ["directories"] | ["recent", "dirs"] => Dirs,
        ["clear", "history"] => ClearHistory,
        ["search"] | ["find"] => Search,
        ["themes"] | ["theme", "picker"] | ["theme", "list"] | ["pick", "theme"] => Themes,
        // A theme can be a file path, so it keeps its case and hyphens.
        ["theme", _, ..] => Theme(tail(input, 1)),
        ["theme"] => return Err(ParseError::Unknown("theme (needs a name)".into())),
        ["fonts"] | ["font", "picker"] | ["font", "list"] | ["pick", "font"] => Fonts,
        ["font", "bigger"] | ["font", "larger"] | ["font", "size", "up"] | ["bigger"] => {
            FontSize(self::FontSize::Step(1))
        }
        ["font", "smaller"] | ["font", "size", "down"] | ["smaller"] => {
            FontSize(self::FontSize::Step(-1))
        }
        ["font", "reset"] | ["font", "size", "reset"] => FontSize(self::FontSize::Reset),
        ["font", "size", _] => FontSize(font_size_arg(input)?),
        ["font", "size"] => return Err(ParseError::BadFontSize),
        // A family name keeps its case and spaces.
        ["font", _, ..] => Font(tail(input, 1)),
        ["font"] => return Err(ParseError::Unknown("font (needs a family name)".into())),
        ["layout", name] => {
            let n = name.to_ascii_lowercase().replace('_', "-");
            if n == "next" || ply_protocol::LayoutPreset::parse(&n).is_some() {
                Layout(n)
            } else {
                return Err(ParseError::BadLayout);
            }
        }
        ["layout"] => Layout("next".into()),
        ["notify", "on"] | ["notices", "on"] => Notify(true),
        ["notify", "off"] | ["notices", "off"] => Notify(false),
        ["notify" | "notices", ..] => return Err(ParseError::BadNotify),
        ["last", "notice"] | ["notice"] | ["go", "notice"] => LastNotice,
        ["peek"] => Peek(None),
        // A tab called "newest" is peeked by its number (`tab 3`) or
        // from the picker.
        ["peek", "newest"] | ["peek", "marked"] => PeekNewest,
        ["peek", _, ..] => Peek(Some(tail(input, 1))),
        // A host or a session keeps its case.
        ["attach"] => return Err(ParseError::BadAttach),
        ["attach", _, ..] => Attach(tail(input, 1)),
        ["remote"] | ["ssh"] => Remote(None),
        // The host and the session keep their case.
        ["remote" | "ssh", _, ..] => Remote(Some(tail(input, 1))),
        ["nop"] | ["none"] | ["nothing"] => Nop,
        [name, ..] => return Err(ParseError::Unknown((*name).to_string())),
        [] => return Err(ParseError::Empty),
    })
}

/// Split direction for an action that creates a pane, given `SplitDir`'s
/// "divider orientation" naming: a vertical divider = side-by-side.
pub fn split_dir(a: &Action) -> Option<SplitDir> {
    match a {
        Action::SplitRight => Some(SplitDir::Vertical),
        Action::SplitDown => Some(SplitDir::Horizontal),
        _ => None,
    }
}

/// Every palette command, one per line, for the help overlay and the AI
/// sidecar's self-knowledge. Keep in step with `parse`. Each line is the
/// command, two or more spaces, then what it does: `commands` splits on
/// that gap, so the help can put the two in its columns.
pub const COMMAND_REFERENCE: &str = "\
split | sp            split the focused pane downward
vsplit | vsp          split the focused pane to the right
new pane              new pane (split right)
close | x             close the focused pane
focus <dir> | next    move focus: left, right, up, down (or h j k l), or the next pane
resize <dir> | grow | shrink   push the focused pane's divider
move pane [dir]       swap the pane with its neighbour
zoom                  toggle zoom of the focused pane
sync                  toggle synchronized input for the tab
break pane            move the pane to its own tab
move pane to          pick a tab of any session; the pane moves there, still running
float | embed         move the pane into / out of the floating layer
floating              show / hide the floating layer
new floating pane     spawn a shell as a float
move float <dir>      nudge a float; grow float / shrink float resize it
stack | unstack       stack the pane with its sibling / split it back out
new stacked pane      spawn a shell stacked on the focused pane
stack next | stack prev   show another member of the stack
layout <name> | next  even-horizontal, even-vertical, main-vertical, main-horizontal, tiled; next cycles
layout master         toggle dwm tiling for the tab: a master pane left, the rest stacked right
promote | master      make the pane the master (dwm zoom); from the master, the next pane takes over
masters + | masters -   one more / one fewer pane in the master column (dwm's nmaster)
tab <n>               go to tab n; also new tab, close tab, next tab, prev tab, move tab left|right
rename tab|session <name>   rename it; a bare `rename pane` / `rename tab` edits in place
sessions              the sessions sidebar, searching (Cmd+o)
new session <name>    create / switch to a session
remote [<host> [<session>]]   a new window on another computer's session, over ssh (`ply attach --host`); bare: pick the host
copy mode             enter copy mode (vi motions; v / V / Ctrl+v select, y yank)
copy | paste          the selection to / from the clipboard
search | find         incremental scrollback search
scroll <how>          up, down, page up, page down, half up, half down, bottom
prompt prev | prompt next   jump between shell prompts
copy output           copy the last command's output
fix last              ask the AI pane for a corrected version of the last failed command
history               every pane's commands, newest first (Enter types one, ⇧Enter runs it)
dirs                  directories by frecency (Enter cds the pane there)
clear history         forget the command history (sessions are untouched)
notify on|off         marks (✓ ✗ •) on tabs and sessions, and desktop notices, for what finishes where you aren't looking (saved)
last notice           go to the pane of the newest notice; again for the one before
peek [<tab name>]     look at another pane of this session and send it one line, without leaving yours (bare: pick the pane)
peek newest           peek at the pane with the newest mark (finished, failed, asking)
diff [staged|<rev>|<a> <b>|<file.patch>]   open a diff viewer pane (delta / bat / less)
files | open          file picker (opens in $EDITOR)
rg | grep             ripgrep picker
ai | ai down          open the AI sidecar right / below
theme <name>          switch theme (preset, Ghostty theme name, or file)
themes                theme picker with live preview (Enter saves it to config.toml)
font <family>         switch font live (any installed face; saved to config.toml)
fonts                 font picker with live preview (Enter saves it)
font size <pt>        font size, saved; font size +1 / -1, bigger, smaller, reset: this run only
keys                  show the key hint for this level and hold it (Tab: next page; Esc closes)
decorations           toggle window decorations
maximize              toggle maximized
fullscreen            toggle fullscreen (⌃⌘f)
mode <name> | normal  enter / leave a key mode
help                  the help overlay
clear all sessions    wipe every session on the daemon
restart now           restart plyterm and its daemon — every shell ends; layout and scrollback return (first checks the new daemon can read the saved sessions' key)
restart anyway        restart now without that check — saved sessions may come up locked until `unlock`
unlock                open locked saved sessions: what `ply store unlock` does (macOS may ask: Always Allow)
upgrade               switch the daemon to the newly installed plyd — every shell keeps running
inspect               the focused pane's terminal state from plyd and the window, differences flagged, to the clipboard (touches nothing)
probe keys            show what the next keys would send instead of sending them (Esc ends)
";

/// `COMMAND_REFERENCE` as `(command, what it does)` pairs, split at each
/// line's first gap of two or more spaces.
pub fn commands() -> impl Iterator<Item = (&'static str, &'static str)> {
    COMMAND_REFERENCE
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| match l.find("  ") {
            Some(i) => (l[..i].trim(), l[i..].trim()),
            None => (l.trim(), ""),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The help shows each command beside its description; a line whose
    /// gap is a single space would show as one long command with none.
    #[test]
    fn every_command_reference_line_has_a_description() {
        let all: Vec<_> = commands().collect();
        assert!(all.len() > 40);
        for (cmd, what) in all {
            assert!(!cmd.is_empty() && !what.is_empty(), "{cmd:?} {what:?}");
        }
    }

    #[test]
    fn parses_notify_on_and_off() {
        assert_eq!(parse("notify on").unwrap(), Action::Notify(true));
        assert_eq!(parse("Notify Off").unwrap(), Action::Notify(false));
        assert_eq!(parse("notices off").unwrap(), Action::Notify(false));
        assert_eq!(parse("notify"), Err(ParseError::BadNotify));
        assert_eq!(parse("notify maybe"), Err(ParseError::BadNotify));
        assert_eq!(parse("last notice").unwrap(), Action::LastNotice);
        assert_eq!(parse("notice").unwrap(), Action::LastNotice);
    }

    #[test]
    fn parses_peek() {
        assert_eq!(parse("peek").unwrap(), Action::Peek(None));
        assert_eq!(parse(" Peek ").unwrap(), Action::Peek(None));
        assert_eq!(parse("peek newest").unwrap(), Action::PeekNewest);
        assert_eq!(parse("peek marked").unwrap(), Action::PeekNewest);
        // A tab's name keeps its case, hyphens and spaces.
        assert_eq!(
            parse("peek Claude Work").unwrap(),
            Action::Peek(Some("Claude Work".into()))
        );
        assert_eq!(
            parse("peek my-tab").unwrap(),
            Action::Peek(Some("my-tab".into()))
        );
        assert!(COMMAND_REFERENCE.contains("\npeek [<tab name>] "));
        assert!(COMMAND_REFERENCE.contains("\npeek newest "));
    }

    #[test]
    fn parses_splits_and_aliases() {
        assert_eq!(parse("sp").unwrap(), Action::SplitDown);
        assert_eq!(parse("split right").unwrap(), Action::SplitRight);
        assert_eq!(parse("VSP").unwrap(), Action::SplitRight);
        assert_eq!(parse("close").unwrap(), Action::ClosePane);
        assert_eq!(parse("quit").unwrap(), Action::Quit);
    }

    #[test]
    fn parses_the_history_pickers() {
        assert_eq!(parse("history").unwrap(), Action::History);
        assert_eq!(parse("dirs").unwrap(), Action::Dirs);
        assert_eq!(parse("Clear History").unwrap(), Action::ClearHistory);
        // Clearing history is its own words: not a way into "clear all
        // sessions", and that one doesn't clear history.
        assert_eq!(parse("clear sessions").unwrap(), Action::ClearAllSessions);
    }

    /// `attach <host>[:<session>]` keeps the host and session as typed.
    #[test]
    fn attach_takes_a_host_and_session_as_typed() {
        assert_eq!(
            parse("attach Work-Mac:Main").unwrap(),
            Action::Attach("Work-Mac:Main".into())
        );
        assert_eq!(parse("attach mini").unwrap(), Action::Attach("mini".into()));
        assert_eq!(parse("attach"), Err(ParseError::BadAttach));
    }

    /// `remote` bare is the host picker; with words, the host and the
    /// session as typed (a destination that reads as an option is kept
    /// whole, for the window to refuse).
    #[test]
    fn remote_takes_a_host_and_a_session_as_typed() {
        assert_eq!(parse("remote").unwrap(), Action::Remote(None));
        assert_eq!(parse(" Remote ").unwrap(), Action::Remote(None));
        assert_eq!(parse("ssh").unwrap(), Action::Remote(None));
        assert_eq!(
            parse("remote megabox").unwrap(),
            Action::Remote(Some("megabox".into()))
        );
        assert_eq!(
            parse("remote Me@Box Work").unwrap(),
            Action::Remote(Some("Me@Box Work".into()))
        );
        assert_eq!(
            parse("remote -oProxyCommand=x").unwrap(),
            Action::Remote(Some("-oProxyCommand=x".into()))
        );
        assert!(COMMAND_REFERENCE.contains("\nremote [<host> [<session>]]"));
    }

    #[test]
    fn restart_needs_now() {
        // The bare word must not end every shell; it only explains.
        assert_eq!(parse("restart").unwrap(), Action::Restart);
        assert_eq!(parse("  Restart ").unwrap(), Action::Restart);
        assert_eq!(parse("restart now").unwrap(), Action::RestartNow);
        assert_eq!(parse("Restart Now").unwrap(), Action::RestartNow);
        assert_eq!(parse("restart-now").unwrap(), Action::RestartNow);
        assert_eq!(parse("restart anyway").unwrap(), Action::RestartAnyway);
        assert_eq!(parse("unlock").unwrap(), Action::Unlock);
        assert_eq!(parse("inspect").unwrap(), Action::InspectPane);
        assert_eq!(parse("inspect pane").unwrap(), Action::InspectPane);
        assert_eq!(parse("probe keys").unwrap(), Action::ProbeKeys);
        assert_eq!(parse("key-probe").unwrap(), Action::ProbeKeys);
        assert_eq!(parse(" Store Unlock ").unwrap(), Action::Unlock);
        assert!(COMMAND_REFERENCE.contains("\nunlock "));
        assert!(COMMAND_REFERENCE.contains("\nrestart anyway "));
        assert_eq!(
            parse("restart later"),
            Err(ParseError::Unknown("restart".into()))
        );
        assert!(COMMAND_REFERENCE.contains("restart now"));
    }

    #[test]
    fn master_layout_and_promote() {
        assert_eq!(
            parse("layout master").unwrap(),
            Action::Layout("master".into())
        );
        assert_eq!(parse("layout DWM").unwrap(), Action::Layout("dwm".into()));
        assert_eq!(parse("promote").unwrap(), Action::Promote);
        assert_eq!(parse("master").unwrap(), Action::Promote);
        assert_eq!(parse("to master").unwrap(), Action::Promote);
        assert_eq!(parse("layout bogus"), Err(ParseError::BadLayout));
        assert!(COMMAND_REFERENCE.contains("\nlayout master "));
        assert!(COMMAND_REFERENCE.contains("\npromote "));
    }

    #[test]
    fn masters_takes_a_signed_step() {
        assert_eq!(parse("masters +").unwrap(), Action::Masters(1));
        assert_eq!(parse("masters -").unwrap(), Action::Masters(-1));
        assert_eq!(parse("masters +2").unwrap(), Action::Masters(2));
        assert_eq!(parse("nmaster -1").unwrap(), Action::Masters(-1));
        assert_eq!(parse("more masters").unwrap(), Action::Masters(1));
        assert_eq!(parse("fewer masters").unwrap(), Action::Masters(-1));
        assert_eq!(parse("masters"), Err(ParseError::BadMasters));
        assert_eq!(parse("masters 2"), Err(ParseError::BadMasters));
        assert_eq!(parse("masters +0"), Err(ParseError::BadMasters));
        assert_eq!(Action::Masters(1).label(), "more master panes");
        assert_eq!(Action::Masters(-1).label(), "fewer master panes");
        assert!(COMMAND_REFERENCE.contains("\nmasters + "));
    }

    #[test]
    fn upgrade_is_one_word() {
        // Nothing ends, so there's no confirming second word to require
        // — and no `upgrade now` to type by analogy with restart.
        assert_eq!(parse("upgrade").unwrap(), Action::Upgrade);
        assert_eq!(parse(" Upgrade ").unwrap(), Action::Upgrade);
        assert_eq!(
            parse("upgrade now"),
            Err(ParseError::Unknown("upgrade".into()))
        );
        assert!(COMMAND_REFERENCE.contains("\nupgrade "));
    }

    #[test]
    fn parses_focus_and_resize() {
        assert_eq!(parse("focus h").unwrap(), Action::Focus(Direction::Left));
        assert_eq!(parse("focus down").unwrap(), Action::Focus(Direction::Down));
        assert_eq!(parse("focus next").unwrap(), Action::FocusNext);
        assert_eq!(parse("focus x"), Err(ParseError::BadFocus));
        assert_eq!(
            parse("resize left").unwrap(),
            Action::Resize(Direction::Left)
        );
        assert_eq!(parse("grow").unwrap(), Action::ResizeGrow);
    }

    #[test]
    fn fullscreen_is_the_window_and_zoom_is_the_pane() {
        assert_eq!(parse("fullscreen").unwrap(), Action::ToggleFullscreen);
        assert_eq!(
            parse("toggle fullscreen").unwrap(),
            Action::ToggleFullscreen
        );
        assert_eq!(parse("zoom").unwrap(), Action::Zoom);
    }

    #[test]
    fn parses_sessions_tabs_modes() {
        assert_eq!(
            parse("rename work").unwrap(),
            Action::RenameSession("work".into())
        );
        assert_eq!(parse("rename pane").unwrap(), Action::RenamePane);
        assert_eq!(parse("new dev").unwrap(), Action::NewSession("dev".into()));
        assert_eq!(parse("new tab").unwrap(), Action::NewTab);
        assert_eq!(parse("tab 3").unwrap(), Action::GoToTab(3));
        assert_eq!(parse("tab 0"), Err(ParseError::BadTab));
        assert_eq!(parse("mode pane").unwrap(), Action::Mode("pane".into()));
        assert_eq!(parse("normal").unwrap(), Action::Mode("normal".into()));
        assert_eq!(parse("scroll page-up").unwrap(), Action::ScrollPageUp);
    }

    #[test]
    fn name_arguments_keep_their_spelling() {
        assert_eq!(
            parse("rename tab My-Work").unwrap(),
            Action::SetTabName("My-Work".into())
        );
        assert_eq!(
            parse("rename tab build logs").unwrap(),
            Action::SetTabName("build logs".into())
        );
        assert_eq!(
            parse("  rename tab  Build  ").unwrap(),
            Action::SetTabName("Build".into())
        );
        assert_eq!(
            parse("rename Work").unwrap(),
            Action::RenameSession("Work".into())
        );
        assert_eq!(
            parse("rename session Foo-Bar").unwrap(),
            Action::RenameSession("Foo-Bar".into())
        );
        assert_eq!(
            parse("new session My Project").unwrap(),
            Action::NewSession("My Project".into())
        );
        assert_eq!(
            parse("new Dev-2").unwrap(),
            Action::NewSession("Dev-2".into())
        );
        assert_eq!(
            parse("theme one-dark").unwrap(),
            Action::Theme("one-dark".into())
        );
        assert_eq!(
            parse("theme Catppuccin Mocha").unwrap(),
            Action::Theme("Catppuccin Mocha".into())
        );
        assert_eq!(
            parse("mode My-Mode").unwrap(),
            Action::Mode("my-mode".into())
        );
        assert_eq!(
            parse("font JetBrains Mono").unwrap(),
            Action::Font("JetBrains Mono".into())
        );
        assert_eq!(parse("fonts").unwrap(), Action::Fonts);
        assert_eq!(
            parse("font size 13.5").unwrap(),
            Action::FontSize(FontSize::Set(135))
        );
        // The split eats the `-`; the sign comes from the raw line.
        assert_eq!(
            parse("font size -1").unwrap(),
            Action::FontSize(FontSize::Step(-1))
        );
        assert_eq!(
            parse("font size +2").unwrap(),
            Action::FontSize(FontSize::Step(2))
        );
        assert_eq!(
            parse("font bigger").unwrap(),
            Action::FontSize(FontSize::Step(1))
        );
        assert_eq!(
            parse("font reset").unwrap(),
            Action::FontSize(FontSize::Reset)
        );
        assert_eq!(parse("font size"), Err(ParseError::BadFontSize));
        assert_eq!(parse("font size huge"), Err(ParseError::BadFontSize));
        // The verbs themselves still match loosely.
        assert_eq!(parse("Rename Tab").unwrap(), Action::RenameTab);
        assert_eq!(parse("rename Pane").unwrap(), Action::RenamePane);
        assert_eq!(
            parse("rename-tab-foo").unwrap(),
            Action::SetTabName("foo".into())
        );
        assert_eq!(parse("new tab").unwrap(), Action::NewTab);
        assert_eq!(parse("new float").unwrap(), Action::NewFloatingPane);
        assert_eq!(parse("new tab oops"), Err(ParseError::BadNew));
        assert_eq!(parse("rename pane oops"), Err(ParseError::BadRename));
    }

    #[test]
    fn unknown_and_empty() {
        assert_eq!(
            parse("frobnicate"),
            Err(ParseError::Unknown("frobnicate".into()))
        );
        assert_eq!(parse("   "), Err(ParseError::Empty));
    }

    #[test]
    fn palette_editing() {
        let mut p = Palette::new();
        for c in "sp".chars() {
            p.insert_char(c);
        }
        assert_eq!(p.text(), "sp");
        assert_eq!(p.submit().unwrap(), Action::SplitDown);
        p.backspace();
        assert_eq!(p.text(), "s");
        p.move_home();
        assert_eq!(p.cursor(), 0);
    }
}
