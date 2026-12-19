//! The state of one agent session as the UI shows it: the chat (user
//! and agent turns), the activity feed (tool calls, diffs, plan,
//! files, the agent's stderr) and whatever the agent is waiting on.
//! Events from [`super::acp`] are folded in here; the transcript is
//! also written to the store so a story's history survives restarts
//! and travels with the database.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use crate::{
    db::Db,
    model::TurnRole,
    work::acp::{AgentEvent, AgentHandle, DiffSummary, PermOption, PlanEntry},
};

/// One chat line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatLine {
    pub role: TurnRole,
    pub text: String,
    /// Still being streamed (an agent line until the turn ends).
    pub streaming: bool,
    /// The stored turn it shows (the first, for merged change lines);
    /// `None` until it is stored.
    pub turn: Option<i64>,
    /// The last stored turn it shows: `turn` but for a change line that
    /// several changes were merged into (consecutive turns).
    pub last: Option<i64>,
}

impl ChatLine {
    fn new(role: TurnRole, text: String, turn: Option<i64>) -> Self {
        Self {
            role,
            text,
            streaming: false,
            turn,
            last: turn,
        }
    }
}

/// Stored turns as chat lines, one each, oldest first; `tools` = keep
/// the change lines (the agent's session shows them, the stored
/// transcript alone does not).
pub fn turn_lines(turns: Vec<crate::model::Turn>, tools: bool) -> Vec<ChatLine> {
    turns
        .into_iter()
        .filter(|t| tools || t.role != TurnRole::Tool)
        .map(|t| ChatLine::new(t.role, t.body, Some(t.id)))
        .collect()
}

/// What an activity line is about (colour / glyph).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActKind {
    Tool,
    Diff,
    Output,
    Thought,
    File,
    Stderr,
    Note,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityLine {
    pub kind: ActKind,
    pub text: String,
}

/// A permission request waiting for the user.
#[derive(Clone, Debug)]
pub struct PendingPermission {
    pub request: serde_json::Value,
    pub title: String,
    pub diffs: Vec<DiffSummary>,
    pub options: Vec<PermOption>,
}

impl PendingPermission {
    /// The option of `kind`, if offered.
    pub fn option(&self, kind: &str) -> Option<&PermOption> {
        self.options.iter().find(|o| o.kind == kind)
    }
}

/// Keep at most this many activity lines.
const ACTIVITY_CAP: usize = 2000;
/// An activity line is cut here (a thought streamed without a newline,
/// a line of the agent's stderr).
const ACTIVITY_LINE_CAP: usize = 4 * 1024;
/// Chat lines kept in memory, at most; the older ones stay in the store
/// and are read back when the chat is scrolled to them.
pub const CHAT_CAP: usize = 500;
/// Bytes of chat kept in memory, at most (the last line always stays).
pub const CHAT_BYTES: usize = 1 << 20;
/// A session unused for [`crate::sweep::MAX_IDLE`] keeps this many chat
/// lines (the rest come back from the store) …
pub const IDLE_CHAT: usize = 50;
/// … and this many activity lines (what mattered in them, the changes
/// and failures, is in the chat and the store too).
pub const IDLE_ACTIVITY: usize = 200;

/// An activity line no longer than [`ACTIVITY_LINE_CAP`].
fn cap_line(text: &mut String) {
    if text.len() > ACTIVITY_LINE_CAP {
        let cut = (0..=ACTIVITY_LINE_CAP)
            .rev()
            .find(|&i| text.is_char_boundary(i))
            .unwrap_or(0);
        text.truncate(cut);
        text.push_str(" … (cut)");
    }
}

/// A tool call's status after which no update is expected.
fn terminal(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled")
}

/// Where a session is: issei asking for repos and instructions in the
/// chat (no agent yet), or the agent running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Intake,
    Agent,
}

pub struct AgentState {
    pub story_id: i64,
    pub stage: Stage,
    /// In intake: the planning question being asked (an index into
    /// `intake::QUESTIONS`); `None` while the repos are being named.
    pub intake_q: Option<usize>,
    /// In intake: the stored projects a local model suggested for a
    /// story with no repos, offered until accepted (an empty line) or
    /// replaced (a typed repo).
    pub suggested: Vec<String>,
    pub handle: Option<AgentHandle>,
    pub agent_name: String,
    /// Handshake done.
    pub started: bool,
    /// A prompt is in flight.
    pub busy: bool,
    /// The child is running.
    pub alive: bool,
    pub chat: Vec<ChatLine>,
    pub activity: Vec<ActivityLine>,
    pub plan: Vec<PlanEntry>,
    pub pending: Option<PendingPermission>,
    pub files: BTreeSet<PathBuf>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub turns: u32,
    /// Sent as soon as the handshake is done: (the story prompt, the
    /// short label the chat shows for it).
    pub queued: Option<(String, String)>,
    /// Paths under here are shown relative (the agent's cwd).
    pub root: Option<PathBuf>,
    /// Tool call id → activity line to update; an id leaves when its
    /// call ends or its line is trimmed.
    tools: HashMap<String, usize>,
    tool_titles: HashMap<String, String>,
    /// `Some(id)`: the stored turns before `id` are not in `chat` (the
    /// view reads them from the store when scrolled to) and every one
    /// from `id` on is, in the store's order; `None`: the chat holds the
    /// whole transcript. Exact because the chat is in the store's order:
    /// a line is stored before any line after it ([`AgentState::settle`]).
    pub earlier: Option<i64>,
    /// The last time the session was used (an event, a line sent).
    used: crate::sweep::Stamp,
}

impl AgentState {
    /// A session over `history` (the stored turns, oldest first: give
    /// it the last [`CHAT_CAP`], `Db::recent_turns`; any more are
    /// trimmed here and read back from the store when scrolled to).
    pub fn new(story_id: i64, history: Vec<crate::model::Turn>) -> Self {
        let first = history.first().map(|t| t.id);
        let mut s = Self {
            story_id,
            stage: Stage::Agent,
            intake_q: None,
            suggested: Vec::new(),
            handle: None,
            agent_name: String::new(),
            started: false,
            busy: false,
            alive: false,
            chat: turn_lines(history, true),
            activity: Vec::new(),
            plan: Vec::new(),
            pending: None,
            files: BTreeSet::new(),
            input_tokens: 0,
            output_tokens: 0,
            turns: 0,
            queued: None,
            root: None,
            tools: HashMap::new(),
            tool_titles: HashMap::new(),
            // The history may be the last page of a longer transcript:
            // what is before its first turn is in the store (asking
            // finds nothing when it was all).
            earlier: first,
            used: crate::sweep::Stamp::new(std::time::Instant::now()),
        };
        s.trim_chat(CHAT_CAP);
        s
    }

    /// The chat as at most `lines` lines and [`CHAT_BYTES`]: the oldest
    /// go (they are in the store; `earlier` says from where).
    fn trim_chat(&mut self, lines: usize) {
        let mut bytes: usize = self.chat.iter().map(|l| l.text.len()).sum();
        let mut drop = 0;
        // A line still streaming is not stored yet: it and what follows
        // it stay.
        while self.chat.len() - drop > 1
            && !self.chat[drop].streaming
            && (self.chat.len() - drop > lines || bytes > CHAT_BYTES)
        {
            bytes -= self.chat[drop].text.len();
            drop += 1;
        }
        if drop == 0 {
            return;
        }
        let gone = self.chat[..drop].iter().filter_map(|l| l.last).max();
        self.chat.drain(..drop);
        // The first turn still here; none stored here yet: the one after
        // the last that went (the next to be stored is no lower).
        if let Some(e) = self
            .chat
            .iter()
            .find_map(|l| l.turn)
            .or(gone.map(|g| g + 1))
        {
            self.earlier = Some(e);
        }
    }

    /// An agent line still streaming at the end of the chat is stored
    /// now, before the line that comes after it: nothing more is added
    /// to it once another line follows (more text starts a new line), and
    /// the store keeps the chat's order - what the view's paging relies
    /// on. Called before anything else is stored.
    fn settle(&mut self, db: &Db) {
        if let Some(l) = self.chat.last_mut()
            && l.role == TurnRole::Agent
            && l.streaming
        {
            l.streaming = false;
            l.turn = db.add_turn(self.story_id, TurnRole::Agent, &l.text).ok();
            l.last = l.turn;
        }
    }

    /// A chat line, the oldest going past [`CHAT_CAP`].
    fn push_chat(&mut self, line: ChatLine) {
        self.chat.push(line);
        self.trim_chat(CHAT_CAP);
    }

    /// The activity as at most `keep` lines; the ids of tool calls whose
    /// line went are forgotten, the others follow their line.
    fn trim_activity(&mut self, keep: usize) {
        if self.activity.len() <= keep {
            return;
        }
        let drop = self.activity.len() - keep;
        self.activity.drain(..drop);
        self.tools.retain(|_, i| {
            if *i < drop {
                return false;
            }
            *i -= drop;
            true
        });
        let tools = &self.tools;
        self.tool_titles.retain(|id, _| tools.contains_key(id));
    }

    /// The age rule ([`crate::sweep`]): a session nobody used for a day
    /// keeps [`IDLE_CHAT`] chat lines (the rest are in the store) and
    /// [`IDLE_ACTIVITY`] activity lines; a waiting permission and a
    /// turn in flight are left alone. The agent behind it is asked to
    /// sweep too (a local model's conversation; its own clock). `true`
    /// when something was released.
    pub fn sweep(&mut self, now: std::time::Instant) -> bool {
        if let Some(h) = &self.handle {
            h.sweep();
        }
        if !self.used.stale(now) || self.busy || self.pending.is_some() {
            return false;
        }
        let before = (self.chat.len(), self.activity.len());
        self.trim_chat(IDLE_CHAT);
        self.trim_activity(IDLE_ACTIVITY);
        self.chat.shrink_to_fit();
        self.activity.shrink_to_fit();
        before != (self.chat.len(), self.activity.len())
    }

    /// Used now (for the age rule).
    pub fn touch(&mut self, now: std::time::Instant) {
        self.used.touch(now);
    }

    /// A session in the intake stage: the chat is issei's, until the
    /// agent starts on the same transcript.
    pub fn intake(story_id: i64, history: Vec<crate::model::Turn>) -> Self {
        let mut s = Self::new(story_id, history);
        s.stage = Stage::Intake;
        s
    }

    /// The developer's line, in the chat and the store (no agent yet).
    pub fn said(&mut self, db: &Db, text: &str) {
        self.used.touch(std::time::Instant::now());
        self.settle(db);
        let turn = db.add_turn(self.story_id, TurnRole::User, text).ok();
        self.push_chat(ChatLine::new(TurnRole::User, text.to_string(), turn));
    }

    pub fn note(&mut self, kind: ActKind, text: impl Into<String>) {
        let mut text = text.into();
        cap_line(&mut text);
        self.activity.push(ActivityLine { kind, text });
        self.trim_activity(ACTIVITY_CAP);
    }

    /// A line from issei itself, in the chat and the store.
    pub fn system(&mut self, db: &Db, text: impl Into<String>) {
        let text = text.into();
        self.settle(db);
        let turn = db.add_turn(self.story_id, TurnRole::System, &text).ok();
        self.push_chat(ChatLine::new(TurnRole::System, text, turn));
    }

    /// The turn is over: the agent line still streaming (only the last
    /// line can be) is final and goes to the store.
    fn finish_streaming(&mut self, db: &Db) {
        self.settle(db);
        self.trim_chat(CHAT_CAP);
    }

    /// A change the agent made, as one chat line (merged into the
    /// previous change line while the agent's text has not moved on).
    fn change(&mut self, db: &Db, text: String) {
        self.settle(db);
        let turn = db.add_turn(self.story_id, TurnRole::Tool, &text).ok();
        match self.chat.last_mut() {
            Some(l) if l.role == TurnRole::Tool => {
                l.text.push('\n');
                l.text.push_str(&text);
                l.last = turn.or(l.last);
            }
            _ => self.push_chat(ChatLine::new(TurnRole::Tool, text, turn)),
        }
    }

    /// A path as the feed shows it: relative to the agent's cwd when
    /// it is under it.
    fn rel(&self, p: &str) -> String {
        match &self.root {
            Some(r) => Path::new(p)
                .strip_prefix(r)
                .map(|x| x.display().to_string())
                .unwrap_or_else(|_| p.to_string()),
            None => p.to_string(),
        }
    }

    /// The user sent `text`: record it and hand it to the agent.
    pub fn send(&mut self, db: &Db, text: &str) -> Result<(), String> {
        self.send_labelled(db, text, None)
    }

    /// Like [`AgentState::send`], but the chat shows `label` instead of
    /// the text (the store keeps the text).
    pub fn send_labelled(
        &mut self,
        db: &Db,
        text: &str,
        label: Option<&str>,
    ) -> Result<(), String> {
        let Some(h) = &self.handle else {
            return Err("no agent running (s starts one)".into());
        };
        if !self.alive || !self.started {
            return Err("the agent is not ready yet".into());
        }
        if self.busy {
            return Err("the agent is still working; c cancels".into());
        }
        let h = h.clone();
        self.used.touch(std::time::Instant::now());
        self.settle(db);
        let turn = db.add_turn(self.story_id, TurnRole::User, text).ok();
        self.push_chat(ChatLine::new(
            TurnRole::User,
            label.unwrap_or(text).to_string(),
            turn,
        ));
        self.busy = true;
        self.turns += 1;
        h.prompt(text);
        Ok(())
    }

    pub fn cancel(&mut self) {
        if let Some(h) = &self.handle
            && self.busy
        {
            h.cancel();
            self.pending = None;
            self.note(ActKind::Note, "cancel requested");
        }
    }

    pub fn stop(&mut self) {
        if let Some(h) = self.handle.take() {
            h.stop();
        }
        self.pending = None;
        self.busy = false;
    }

    /// Answer the open permission request with `option_id`.
    pub fn answer(&mut self, option_id: &str) {
        if let (Some(h), Some(p)) = (self.handle.clone(), self.pending.take()) {
            let name = p
                .options
                .iter()
                .find(|o| o.id == option_id)
                .map(|o| o.name.clone())
                .unwrap_or_else(|| option_id.to_string());
            self.note(ActKind::Note, format!("{} → {name}", p.title));
            h.answer(p.request, option_id);
        }
    }

    /// Fold one agent event in; a notice for the status line, if any.
    pub fn apply(&mut self, db: &Db, ev: &AgentEvent) -> Option<String> {
        self.used.touch(std::time::Instant::now());
        match ev {
            AgentEvent::Started { agent } => {
                self.agent_name = agent.clone();
                self.started = true;
                self.alive = true;
                self.note(ActKind::Note, format!("{agent} ready"));
                if let Some((text, label)) = self.queued.take()
                    && let Err(e) = self.send_labelled(db, &text, Some(&label))
                {
                    self.note(ActKind::Error, e);
                }
                None
            }
            AgentEvent::Text(t) => {
                match self.chat.last_mut() {
                    Some(l) if l.role == TurnRole::Agent && l.streaming => l.text.push_str(t),
                    _ => self.push_chat(ChatLine {
                        streaming: true,
                        ..ChatLine::new(TurnRole::Agent, t.clone(), None)
                    }),
                }
                None
            }
            AgentEvent::Thought(t) => {
                match self.activity.last_mut() {
                    // A thought goes on in its line up to the line cap,
                    // then in the next one.
                    Some(l)
                        if l.kind == ActKind::Thought
                            && !l.text.ends_with('\n')
                            && l.text.len() + t.len() <= ACTIVITY_LINE_CAP =>
                    {
                        l.text.push_str(t)
                    }
                    _ => self.note(ActKind::Thought, t.clone()),
                }
                None
            }
            AgentEvent::ToolCall {
                id,
                title,
                kind,
                status,
                locations,
            } => {
                let locs: Vec<String> = locations.iter().map(|l| self.rel(l)).collect();
                let mut text = format!("{kind:<7} {title}  [{status}]");
                if !locs.is_empty() && !title.contains(&locs[0]) {
                    text.push_str(&format!("  {}", locs.join(", ")));
                }
                self.note(ActKind::Tool, text);
                if !terminal(status) {
                    self.tools.insert(id.clone(), self.activity.len() - 1);
                    self.tool_titles.insert(id.clone(), title.clone());
                }
                None
            }
            AgentEvent::ToolUpdate {
                id,
                title,
                kind,
                status,
                locations,
                diffs,
                output,
            } => {
                let title = title
                    .clone()
                    .or_else(|| self.tool_titles.get(id).cloned())
                    .unwrap_or_else(|| id.clone());
                let kind = kind.clone().unwrap_or_else(|| "tool".into());
                let status = status.clone().unwrap_or_else(|| "in_progress".into());
                let locs: Vec<String> = locations.iter().map(|l| self.rel(l)).collect();
                let mut text = format!("{kind:<7} {title}  [{status}]");
                if !locs.is_empty() && !title.contains(&locs[0]) {
                    text.push_str(&format!("  {}", locs.join(", ")));
                }
                cap_line(&mut text);
                match self.tools.get(id).copied() {
                    Some(i) if i < self.activity.len() => self.activity[i].text = text,
                    _ => {
                        self.note(ActKind::Tool, text);
                        self.tools.insert(id.clone(), self.activity.len() - 1);
                    }
                }
                // Its last word: nothing will update its line again.
                if terminal(&status) {
                    self.tools.remove(id);
                    self.tool_titles.remove(id);
                } else {
                    self.tool_titles.insert(id.clone(), title.clone());
                }
                for d in diffs {
                    let (plus, minus) = diff_counts(d);
                    let shown = self.rel(&d.path);
                    self.note(ActKind::Diff, format!("  ± {shown} (+{plus} −{minus})"));
                    self.files.insert(PathBuf::from(&d.path));
                    // The change itself in the chat too, so the
                    // conversation reads as what happened.
                    self.change(db, format!("± {shown} (+{plus} −{minus})"));
                }
                if let Some(o) = output {
                    for line in o.lines().take(12) {
                        self.note(ActKind::Output, format!("  │ {line}"));
                    }
                    if o.lines().count() > 12 {
                        self.note(ActKind::Output, "  │ …");
                    }
                }
                if status == "failed" {
                    self.change(db, format!("{kind} {title} failed"));
                }
                None
            }
            AgentEvent::Plan(p) => {
                self.plan = p.clone();
                None
            }
            AgentEvent::Permission {
                request,
                title,
                diffs,
                options,
            } => {
                self.pending = Some(PendingPermission {
                    request: request.clone(),
                    title: title.clone(),
                    diffs: diffs.clone(),
                    options: options.clone(),
                });
                self.note(ActKind::Note, format!("permission: {title}"));
                Some(format!("the agent asks: {title} — y allow, n reject"))
            }
            AgentEvent::FileWritten(p) => {
                self.files.insert(p.clone());
                let shown = self.rel(&p.display().to_string());
                self.note(ActKind::File, format!("wrote {shown}"));
                self.change(db, format!("wrote {shown}"));
                None
            }
            AgentEvent::TurnDone {
                stop_reason,
                input_tokens,
                output_tokens,
            } => {
                self.busy = false;
                self.pending = None;
                self.input_tokens += input_tokens.unwrap_or(0);
                self.output_tokens += output_tokens.unwrap_or(0);
                self.finish_streaming(db);
                if stop_reason != "end_turn" {
                    self.system(db, format!("turn ended: {stop_reason}"));
                }
                self.note(ActKind::Note, format!("turn done ({stop_reason})"));
                Some(match stop_reason.as_str() {
                    "end_turn" => "the agent finished its turn".into(),
                    r => format!("turn ended: {r}"),
                })
            }
            AgentEvent::Stderr(l) => {
                self.note(ActKind::Stderr, l.clone());
                None
            }
            AgentEvent::Error(e) => {
                self.busy = false;
                self.pending = None;
                self.note(ActKind::Error, e.clone());
                self.system(db, format!("error: {e}"));
                Some(format!("agent: {e}"))
            }
            AgentEvent::Exited => {
                self.alive = false;
                self.busy = false;
                self.pending = None;
                self.handle = None;
                self.finish_streaming(db);
                self.note(ActKind::Note, "agent exited");
                Some("the agent exited".into())
            }
        }
    }
}

/// Added and removed line counts of a diff.
pub fn diff_counts(d: &DiffSummary) -> (usize, usize) {
    let old: Vec<&str> = d.old_text.as_deref().unwrap_or("").lines().collect();
    let new: Vec<&str> = d.new_text.lines().collect();
    let common = old.iter().filter(|l| new.contains(l)).count();
    (
        new.len() - common.min(new.len()),
        old.len() - common.min(old.len()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Story;

    fn db_with_story() -> (tempfile::TempDir, Db, i64) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut s = Story::new("X-1");
        db.insert_story(&mut s).unwrap();
        let id = s.id.unwrap();
        (dir, db, id)
    }

    #[test]
    fn streams_text_updates_tools_and_persists_turns() {
        let (_d, db, id) = db_with_story();
        let mut st = AgentState::new(id, Vec::new());
        st.apply(
            &db,
            &AgentEvent::Started {
                agent: "fake".into(),
            },
        );
        assert!(st.started && st.alive);
        st.apply(&db, &AgentEvent::Text("Hel".into()));
        st.apply(&db, &AgentEvent::Text("lo".into()));
        assert_eq!(st.chat.len(), 1);
        assert_eq!(st.chat[0].text, "Hello");
        assert!(st.chat[0].streaming);
        st.apply(
            &db,
            &AgentEvent::ToolCall {
                id: "t1".into(),
                title: "Edit a.rs".into(),
                kind: "edit".into(),
                status: "pending".into(),
                locations: vec![],
            },
        );
        st.apply(
            &db,
            &AgentEvent::ToolUpdate {
                id: "t1".into(),
                title: None,
                kind: None,
                status: Some("completed".into()),
                locations: vec![],
                diffs: vec![DiffSummary {
                    path: "a.rs".into(),
                    old_text: Some("x\ny\n".into()),
                    new_text: "x\nz\nw\n".into(),
                }],
                output: Some("ok".into()),
            },
        );
        assert!(
            st.activity[1].text.contains("[completed]"),
            "{:?}",
            st.activity
        );
        assert!(
            st.activity
                .iter()
                .any(|l| l.text.contains("± a.rs (+2 −1)"))
        );
        assert!(st.files.contains(&PathBuf::from("a.rs")));
        let n = st.apply(
            &db,
            &AgentEvent::TurnDone {
                stop_reason: "end_turn".into(),
                input_tokens: Some(3),
                output_tokens: Some(4),
            },
        );
        assert!(n.unwrap().contains("finished"));
        assert!(!st.busy && !st.chat[0].streaming);
        let turns = db.list_turns(id).unwrap();
        // Stored in the order shown: the text, then the change after it
        // (the text was stored when the change came).
        assert_eq!(turns.len(), 2, "{turns:?}");
        assert_eq!(turns[0].body, "Hello");
        assert_eq!(turns[1].role, TurnRole::Tool);
        assert_eq!((st.input_tokens, st.output_tokens), (3, 4));

        // The change is a chat line too (what happened, in the
        // conversation), and reopening loads both, in the same order.
        assert_eq!(st.chat[1].role, TurnRole::Tool);
        assert_eq!(st.chat[1].text, "± a.rs (+2 −1)");
        let again = AgentState::new(id, db.list_turns(id).unwrap());
        assert_eq!(again.chat.len(), 2);
        assert_eq!(again.chat[0].role, TurnRole::Agent);
        assert_eq!(again.chat[1].role, TurnRole::Tool);
    }

    fn tool_call(id: &str, title: &str) -> AgentEvent {
        AgentEvent::ToolCall {
            id: id.into(),
            title: title.into(),
            kind: "read".into(),
            status: "pending".into(),
            locations: vec![],
        }
    }

    fn tool_update(id: &str, status: &str) -> AgentEvent {
        AgentEvent::ToolUpdate {
            id: id.into(),
            title: None,
            kind: None,
            status: Some(status.into()),
            locations: vec![],
            diffs: vec![],
            output: None,
        }
    }

    /// A tool call whose activity line was trimmed away: a late update
    /// is a new line, never written over the line now at its old
    /// index.
    #[test]
    fn a_late_update_of_a_trimmed_tool_never_overwrites_another_line() {
        let (_d, db, id) = db_with_story();
        let mut st = AgentState::new(id, Vec::new());
        st.apply(&db, &tool_call("t1", "read early.rs"));
        for i in 0..ACTIVITY_CAP {
            st.note(ActKind::Note, format!("note {i}"));
        }
        assert!(
            !st.activity[0].text.contains("early.rs"),
            "t1's line is gone"
        );
        st.apply(&db, &tool_update("t1", "in_progress"));
        let (last, rest) = st.activity.split_last().unwrap();
        assert!(
            rest.iter().all(|l| l.text.starts_with("note ")),
            "a note was written over: {:?}",
            &rest[..2]
        );
        assert!(last.text.contains("[in_progress]"), "{last:?}");
    }

    #[test]
    fn a_tool_id_is_forgotten_once_it_ends_or_its_line_is_trimmed() {
        let (_d, db, id) = db_with_story();
        let mut st = AgentState::new(id, Vec::new());
        st.apply(&db, &tool_call("t1", "read a.rs"));
        st.apply(&db, &tool_call("t2", "read b.rs"));
        st.apply(&db, &tool_update("t1", "completed"));
        assert!(!st.tools.contains_key("t1") && !st.tool_titles.contains_key("t1"));
        assert!(st.tools.contains_key("t2"));
        for i in 0..ACTIVITY_CAP {
            st.note(ActKind::Note, format!("note {i}"));
        }
        assert!(st.tools.is_empty() && st.tool_titles.is_empty());
    }

    /// The chat in memory stays within its bound however long the
    /// session runs; every line is still in the store, and a session
    /// opened again starts from the last page of it.
    #[test]
    fn the_chat_is_bounded_in_memory_and_whole_in_the_store() {
        let (_d, db, id) = db_with_story();
        let mut st = AgentState::new(id, Vec::new());
        let n = CHAT_CAP * 3;
        for i in 0..n {
            st.system(&db, format!("line {i}"));
            assert!(st.chat.len() <= CHAT_CAP);
        }
        assert_eq!(st.chat.last().unwrap().text, format!("line {}", n - 1));
        let floor = st.earlier.expect("older lines are in the store");
        assert_eq!(st.chat[0].turn, Some(floor));
        // Nothing lost: everything before the floor is in the store.
        let stored = db.list_turns(id).unwrap();
        assert_eq!(stored.len(), n);
        let before = db.turns_before(id, floor, usize::MAX).unwrap();
        assert_eq!(before.len() + st.chat.len(), n);
        assert_eq!(before[0].body, "line 0");
        // Reopened: the last page, the rest before its floor.
        let again = AgentState::new(id, db.recent_turns(id, CHAT_CAP).unwrap());
        assert_eq!(again.chat.len(), CHAT_CAP);
        assert_eq!(again.earlier, again.chat[0].turn);
        assert_eq!(again.chat.last().unwrap().text, format!("line {}", n - 1));
        // By bytes too: a few big lines push the old ones out.
        let big = "x".repeat(CHAT_BYTES / 4);
        for _ in 0..8 {
            st.system(&db, big.clone());
        }
        let bytes: usize = st.chat.iter().map(|l| l.text.len()).sum();
        assert!(bytes <= CHAT_BYTES, "{bytes}");
    }

    /// A line still streaming is never trimmed before it is stored, and
    /// it is stored before whatever comes after it: the store keeps the
    /// chat's order, and the chat's floor (`earlier`) is exact.
    #[test]
    fn a_streaming_line_is_kept_until_it_is_stored_in_its_place() {
        let (_d, db, id) = db_with_story();
        let mut st = AgentState::new(id, Vec::new());
        for i in 0..CHAT_CAP * 2 {
            st.system(&db, format!("line {i}"));
            st.apply(&db, &AgentEvent::Text(format!("text {i}")));
            assert!(st.chat.last().unwrap().streaming, "the newest line stays");
            st.change(&db, format!("change {i}"));
        }
        st.apply(&db, &AgentEvent::Text("the answer".into()));
        st.apply(
            &db,
            &AgentEvent::TurnDone {
                stop_reason: "end_turn".into(),
                input_tokens: None,
                output_tokens: None,
            },
        );
        assert!(st.chat.len() <= CHAT_CAP);
        let turns = db.list_turns(id).unwrap();
        let bodies: Vec<&str> = turns.iter().map(|t| t.body.as_str()).collect();
        assert_eq!(&bodies[..3], ["line 0", "text 0", "change 0"]);
        assert_eq!(bodies.last(), Some(&"the answer"));
        // What the chat holds is the store from `earlier` on, line for
        // line.
        let from = st.earlier.unwrap();
        let tail: Vec<&str> = turns
            .iter()
            .filter(|t| t.id >= from)
            .map(|t| t.body.as_str())
            .collect();
        let chat: Vec<&str> = st.chat.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(tail, chat);
    }

    /// Big lines can push out every stored line and leave only the one
    /// still streaming: the floor is then where that one will be stored,
    /// so the lines after it are not taken for older ones.
    #[test]
    fn the_floor_stays_exact_when_only_an_unstored_line_is_left() {
        let (_d, db, id) = db_with_story();
        let mut st = AgentState::new(id, Vec::new());
        for i in 0..6 {
            st.system(&db, format!("{i}{}", "s".repeat(200 * 1024)));
        }
        st.apply(&db, &AgentEvent::Text("a".repeat(900 * 1024)));
        assert_eq!(st.chat.len(), 1, "only the streaming line is left");
        st.system(&db, "after");
        let from = st.earlier.unwrap();
        let tail: Vec<String> = db
            .list_turns(id)
            .unwrap()
            .into_iter()
            .filter(|t| t.id >= from)
            .map(|t| t.body)
            .collect();
        let chat: Vec<String> = st.chat.iter().map(|l| l.text.clone()).collect();
        assert_eq!(tail.len(), chat.len());
        assert!(tail == chat, "the chat is not the store from its floor on");
    }

    /// The age rule with a moved clock: a session unused for a day keeps
    /// a short tail (the rest in the store); one used within the day,
    /// or with a turn in flight, keeps everything.
    #[test]
    fn a_session_unused_for_a_day_is_trimmed_and_a_used_one_stays() {
        use std::time::{Duration, Instant};
        let h = Duration::from_secs(3600);
        let (_d, db, id) = db_with_story();
        let mut st = AgentState::new(id, Vec::new());
        for i in 0..300 {
            st.system(&db, format!("line {i}"));
            st.note(ActKind::Note, format!("note {i}"));
        }
        let t0 = Instant::now();
        assert!(!st.sweep(t0 + 23 * h), "used within the day");
        assert_eq!(st.chat.len(), 300);
        st.touch(t0 + 20 * h);
        assert!(!st.sweep(t0 + 25 * h), "used at 20 h");
        st.busy = true;
        assert!(!st.sweep(t0 + 50 * h), "a turn in flight");
        st.busy = false;
        assert!(st.sweep(t0 + 50 * h));
        assert_eq!(st.chat.len(), IDLE_CHAT);
        assert_eq!(st.activity.len(), IDLE_ACTIVITY);
        assert_eq!(st.chat.last().unwrap().text, "line 299");
        // Stored turns survive and come back.
        let floor = st.earlier.unwrap();
        assert_eq!(
            db.turns_before(id, floor, usize::MAX).unwrap().len() + IDLE_CHAT,
            300
        );
    }

    #[test]
    fn an_activity_line_is_capped() {
        let (_d, db, id) = db_with_story();
        let mut st = AgentState::new(id, Vec::new());
        st.apply(&db, &AgentEvent::Stderr("e".repeat(100_000)));
        for _ in 0..100 {
            st.apply(&db, &AgentEvent::Thought("t".repeat(1000)));
        }
        assert!(
            st.activity
                .iter()
                .all(|l| l.text.len() <= ACTIVITY_LINE_CAP + 16),
            "{:?}",
            st.activity.iter().map(|l| l.text.len()).collect::<Vec<_>>()
        );
        let thought: usize = st
            .activity
            .iter()
            .filter(|l| l.kind == ActKind::Thought)
            .map(|l| l.text.len())
            .sum();
        assert_eq!(thought, 100_000, "a long thought goes on in new lines");
    }

    #[test]
    fn permission_and_exit() {
        let (_d, db, id) = db_with_story();
        let mut st = AgentState::new(id, Vec::new());
        let n = st.apply(
            &db,
            &AgentEvent::Permission {
                request: serde_json::json!(5),
                title: "Edit x".into(),
                diffs: vec![],
                options: vec![PermOption {
                    id: "a".into(),
                    name: "Allow".into(),
                    kind: "allow_once".into(),
                }],
            },
        );
        assert!(n.unwrap().contains("y allow"));
        assert_eq!(
            st.pending
                .as_ref()
                .unwrap()
                .option("allow_once")
                .unwrap()
                .id,
            "a"
        );
        assert!(st.send(&db, "hi").is_err(), "no handle");
        st.apply(&db, &AgentEvent::Exited);
        assert!(!st.alive && st.pending.is_none());
    }
}
