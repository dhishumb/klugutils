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
    /// Tool call id → activity line to update.
    tools: HashMap<String, usize>,
    tool_titles: HashMap<String, String>,
}

impl AgentState {
    pub fn new(story_id: i64, history: Vec<crate::model::Turn>) -> Self {
        Self {
            story_id,
            stage: Stage::Agent,
            intake_q: None,
            suggested: Vec::new(),
            handle: None,
            agent_name: String::new(),
            started: false,
            busy: false,
            alive: false,
            chat: history
                .into_iter()
                .map(|t| ChatLine {
                    role: t.role,
                    text: t.body,
                    streaming: false,
                })
                .collect(),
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
        }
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
        let _ = db.add_turn(self.story_id, TurnRole::User, text);
        self.chat.push(ChatLine {
            role: TurnRole::User,
            text: text.to_string(),
            streaming: false,
        });
    }

    pub fn note(&mut self, kind: ActKind, text: impl Into<String>) {
        self.activity.push(ActivityLine {
            kind,
            text: text.into(),
        });
        if self.activity.len() > ACTIVITY_CAP {
            let drop = self.activity.len() - ACTIVITY_CAP;
            self.activity.drain(..drop);
            for i in self.tools.values_mut() {
                *i = i.saturating_sub(drop);
            }
        }
    }

    /// A line from issei itself, in the chat and the store.
    pub fn system(&mut self, db: &Db, text: impl Into<String>) {
        let text = text.into();
        let _ = db.add_turn(self.story_id, TurnRole::System, &text);
        self.chat.push(ChatLine {
            role: TurnRole::System,
            text,
            streaming: false,
        });
    }

    /// The turn is over: every agent line still streaming is final and
    /// goes to the store (a change line may sit after the last one).
    fn finish_streaming(&mut self, db: &Db) {
        let story_id = self.story_id;
        for l in self
            .chat
            .iter_mut()
            .filter(|l| l.role == TurnRole::Agent && l.streaming)
        {
            l.streaming = false;
            let _ = db.add_turn(story_id, TurnRole::Agent, &l.text);
        }
    }

    /// A change the agent made, as one chat line (merged into the
    /// previous change line while the agent's text has not moved on).
    fn change(&mut self, db: &Db, text: String) {
        let _ = db.add_turn(self.story_id, TurnRole::Tool, &text);
        match self.chat.last_mut() {
            Some(l) if l.role == TurnRole::Tool => {
                l.text.push('\n');
                l.text.push_str(&text);
            }
            _ => self.chat.push(ChatLine {
                role: TurnRole::Tool,
                text,
                streaming: false,
            }),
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
        let _ = db.add_turn(self.story_id, TurnRole::User, text);
        self.chat.push(ChatLine {
            role: TurnRole::User,
            text: label.unwrap_or(text).to_string(),
            streaming: false,
        });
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
                    _ => self.chat.push(ChatLine {
                        role: TurnRole::Agent,
                        text: t.clone(),
                        streaming: true,
                    }),
                }
                None
            }
            AgentEvent::Thought(t) => {
                match self.activity.last_mut() {
                    Some(l) if l.kind == ActKind::Thought && !l.text.ends_with('\n') => {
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
                self.tools.insert(id.clone(), self.activity.len() - 1);
                self.tool_titles.insert(id.clone(), title.clone());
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
                if let Some(t) = title.clone().into() {
                    self.tool_titles.insert(id.clone(), t);
                }
                let kind = kind.clone().unwrap_or_else(|| "tool".into());
                let status = status.clone().unwrap_or_else(|| "in_progress".into());
                let locs: Vec<String> = locations.iter().map(|l| self.rel(l)).collect();
                let mut text = format!("{kind:<7} {title}  [{status}]");
                if !locs.is_empty() && !title.contains(&locs[0]) {
                    text.push_str(&format!("  {}", locs.join(", ")));
                }
                match self.tools.get(id).copied() {
                    Some(i) if i < self.activity.len() => self.activity[i].text = text,
                    _ => {
                        self.note(ActKind::Tool, text);
                        self.tools.insert(id.clone(), self.activity.len() - 1);
                    }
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
        assert_eq!(turns.len(), 2, "{turns:?}");
        assert_eq!(turns[0].role, TurnRole::Tool);
        assert_eq!(turns[1].body, "Hello");
        assert_eq!((st.input_tokens, st.output_tokens), (3, 4));

        // The change is a chat line too (what happened, in the
        // conversation), and reopening loads both.
        assert_eq!(st.chat[1].role, TurnRole::Tool);
        assert_eq!(st.chat[1].text, "± a.rs (+2 −1)");
        let again = AgentState::new(id, db.list_turns(id).unwrap());
        assert_eq!(again.chat.len(), 2);
        assert_eq!(again.chat[0].role, TurnRole::Tool);
        assert_eq!(again.chat[1].role, TurnRole::Agent);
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
