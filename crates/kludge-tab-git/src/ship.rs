//! The ship pipeline: "I am done coding" as one flow. `W` in the Git
//! tab, `!ship --commit|--pr` in chat and `<leader> t S` in the editor
//! open it over the modified files (or the files it was started on).
//!
//! Steps `tests` -> `format` -> `pre-commit` -> `stage` -> `commit` ->
//! `push` -> `PR`, each a row with its state; the selected row's output
//! fills the right pane (a read-only vim viewer). The commands come from
//! the repo's `ProjectProfile` (`kludge-agents`: cache -> `[coder.ship]`
//! -> Justfile / Makefile / package.json -> markers). Every step that
//! writes stops first: `stage` and `push` show what they will do and ask
//! y/N; `commit` and `PR` open the commit / PR editor on the agent's
//! draft (`:wq` goes on, `:q` aborts).
//!
//! [`Pipeline`] is pure state + keys (keys return [`Cmd`]s the tab
//! executes); the async functions below run on the tab's worker, every
//! process through `cmd::spawn_cmd` (the session's child env), output
//! streamed back line by line. The pipeline is per session and keeps its
//! state when the view is left (`Esc`).

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kludge_buffer::viewer::{ViewerAct, ViewerKeys};
use kludge_config::Config;
use kludge_storage::KvStore;
use kludge_tab_api::ShipThrough;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::git::cmd::spawn_cmd;
use crate::ops;

/// Lines of output a step keeps (the oldest drop first).
const OUTPUT_CAP: usize = 10_000;
/// Lines of the staged diff the commit draft's prompt carries.
pub const DIFF_PROMPT_LINES: usize = 400;

/// One step of the pipeline, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    Tests,
    Format,
    PreCommit,
    Stage,
    Commit,
    Push,
    Pr,
}

impl Step {
    /// Every step, in pipeline order.
    pub const ALL: [Step; 7] = [
        Step::Tests,
        Step::Format,
        Step::PreCommit,
        Step::Stage,
        Step::Commit,
        Step::Push,
        Step::Pr,
    ];

    /// The row's label.
    pub fn label(self) -> &'static str {
        match self {
            Step::Tests => "tests",
            Step::Format => "format",
            Step::PreCommit => "pre-commit",
            Step::Stage => "stage",
            Step::Commit => "commit",
            Step::Push => "push",
            Step::Pr => "PR",
        }
    }

    fn index(self) -> usize {
        Step::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// A step's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Running,
    Ok(Duration),
    Failed(Duration),
    Skipped(String),
}

impl State {
    /// `pending` / `running` / `ok 12s` / `failed 3s` / `skipped`.
    pub fn label(&self) -> String {
        match self {
            State::Pending => "pending".into(),
            State::Running => "running".into(),
            State::Ok(d) => format!("ok {}", secs(*d)),
            State::Failed(d) => format!("failed {}", secs(*d)),
            State::Skipped(_) => "skipped".into(),
        }
    }

    fn done(&self) -> bool {
        matches!(self, State::Ok(_) | State::Skipped(_))
    }
}

fn secs(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 10.0 {
        format!("{s:.1}s")
    } else {
        format!("{}s", s.round() as u64)
    }
}

/// The repo's test / format / pre-commit commands (empty: none).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commands {
    pub test: Vec<String>,
    pub format: Vec<String>,
    pub pre_commit: Vec<String>,
    /// `ProjectProfile::summary_line`, for the title.
    pub summary: String,
}

impl Commands {
    /// The argv a command step runs.
    pub fn argv(&self, step: Step) -> &[String] {
        match step {
            Step::Tests => &self.test,
            Step::Format => &self.format,
            Step::PreCommit => &self.pre_commit,
            _ => &[],
        }
    }
}

/// What a writing step will do, fetched on the worker before its stop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Prepared {
    /// `git status --short` plus what `y` stages.
    Stage { listing: String },
    /// The commit draft's prompt.
    Commit { branch: String, prompt: String },
    /// Where `y` pushes; `set_upstream` adds `-u` (a new branch).
    Push {
        remote: String,
        branch: String,
        set_upstream: bool,
    },
    /// The PR draft's prompt.
    Pr {
        base: String,
        head: String,
        prompt: String,
    },
}

/// A y/N stop waiting for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    Stage {
        listing: String,
    },
    Push {
        remote: String,
        branch: String,
        set_upstream: bool,
    },
}

impl Stop {
    /// The question the status row asks.
    pub fn prompt(&self) -> String {
        match self {
            Stop::Stage { .. } => "stage these changes?".into(),
            Stop::Push {
                remote,
                branch,
                set_upstream,
            } => {
                if *set_upstream {
                    format!("push {branch} to {remote} (-u: new branch)?")
                } else {
                    format!("push {branch} to {remote}?")
                }
            }
        }
    }
}

/// Something a key asks the tab to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// Run the next step (`Enter`, `a`, `r`).
    Next,
    /// Answer the y/N stop.
    Answer(bool),
    /// Leave the view (the pipeline keeps its state).
    Close,
    /// Hand the failing step's output to the agent to fix.
    Fix(Step),
    /// Copy this text.
    Copy(String),
}

/// Which pane has the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Steps,
    Output,
}

/// One step's row.
#[derive(Clone, Debug)]
pub struct Row {
    pub step: Step,
    pub state: State,
    pub output: Vec<String>,
    started: Option<Instant>,
}

/// The pipeline's state (per session).
pub struct Pipeline {
    /// Results for another pipeline are dropped.
    pub token: u64,
    pub repo: PathBuf,
    /// Repo-relative files the ship was started on; empty = every
    /// modified tracked file (`git add -u`).
    pub files: Vec<String>,
    pub through: ShipThrough,
    pub rows: Vec<Row>,
    pub cursor: usize,
    /// `a`: keep going after each step until a stop or a failure.
    pub auto: bool,
    /// Run the next step once the commands have resolved.
    pub start_when_ready: bool,
    /// `None` until the profile has resolved.
    pub commands: Option<Commands>,
    pub stop: Option<Stop>,
    /// A writing step whose stop is being prepared on the worker.
    pub preparing: Option<Step>,
    pub focus: Focus,
    /// The output viewer's cursor row and its vim keys.
    pub out_row: usize,
    out_scroll: usize,
    pub keys: ViewerKeys,
    pub message: Option<String>,
    /// The PR `gh pr create` printed.
    pub pr_url: Option<String>,
    /// Output rows drawn last frame.
    pub viewport: u16,
    /// The output viewer's `/` (or `?`, `search_back`) prompt while typed.
    pub search: Option<String>,
    search_back: bool,
    last_search: Option<(String, bool)>,
}

impl Pipeline {
    /// A fresh pipeline; the steps past `through` are skipped.
    pub fn new(token: u64, repo: PathBuf, files: Vec<String>, through: ShipThrough) -> Self {
        let rows = Step::ALL
            .iter()
            .map(|&step| Row {
                step,
                state: if through == ShipThrough::Commit && matches!(step, Step::Push | Step::Pr) {
                    State::Skipped("not requested (--commit)".into())
                } else {
                    State::Pending
                },
                output: Vec::new(),
                started: None,
            })
            .collect();
        Self {
            token,
            repo,
            files,
            through,
            rows,
            cursor: 0,
            auto: false,
            start_when_ready: false,
            commands: None,
            stop: None,
            preparing: None,
            focus: Focus::Steps,
            out_row: 0,
            out_scroll: 0,
            keys: ViewerKeys::default(),
            message: None,
            pr_url: None,
            viewport: 20,
            search: None,
            search_back: false,
            last_search: None,
        }
    }

    /// The row of `step`.
    pub fn row(&self, step: Step) -> &Row {
        &self.rows[step.index()]
    }

    fn row_mut(&mut self, step: Step) -> &mut Row {
        &mut self.rows[step.index()]
    }

    /// The step `Enter` runs: the first one not done, unless it failed
    /// (then `r` re-runs it) or is running.
    pub fn next_step(&self) -> Option<Step> {
        let r = self.rows.iter().find(|r| !r.state.done())?;
        (r.state == State::Pending).then_some(r.step)
    }

    /// The failed step, if any.
    pub fn failed(&self) -> Option<Step> {
        self.rows
            .iter()
            .find(|r| matches!(r.state, State::Failed(_)))
            .map(|r| r.step)
    }

    /// A step is running or a stop is being prepared.
    pub fn busy(&self) -> bool {
        self.preparing.is_some() || self.rows.iter().any(|r| r.state == State::Running)
    }

    /// Every step is done (ok or skipped).
    pub fn finished(&self) -> bool {
        self.rows.iter().all(|r| r.state.done())
    }

    /// `step` starts running: its output clears, the cursor follows.
    pub fn start(&mut self, step: Step) {
        self.select(step.index());
        let r = self.row_mut(step);
        r.state = State::Running;
        r.output.clear();
        r.started = Some(Instant::now());
    }

    /// `step` finished; its time is measured from [`Pipeline::start`].
    pub fn finish(&mut self, step: Step, ok: bool) {
        let r = self.row_mut(step);
        let took = r.started.map_or(Duration::ZERO, |t| t.elapsed());
        r.state = if ok {
            State::Ok(took)
        } else {
            State::Failed(took)
        };
        if !ok {
            self.auto = false;
        }
    }

    /// `step` failed before it could run (a prepare error): `why` is its
    /// output.
    pub fn fail_with(&mut self, step: Step, why: &str) {
        self.select(step.index());
        let r = self.row_mut(step);
        r.output = why.lines().map(str::to_string).collect();
        r.state = State::Failed(Duration::ZERO);
        self.auto = false;
    }

    /// `step` won't run, because `why`.
    pub fn skip(&mut self, step: Step, why: &str) {
        let r = self.row_mut(step);
        r.state = State::Skipped(why.to_string());
        r.output = vec![format!("skipped: {why}")];
    }

    /// A failed step goes back to pending (`r`).
    pub fn reset_failed(&mut self) -> Option<Step> {
        let step = self.failed()?;
        self.row_mut(step).state = State::Pending;
        Some(step)
    }

    /// A line of `step`'s output.
    pub fn push_output(&mut self, step: Step, line: String) {
        let r = self.row_mut(step);
        if r.output.len() >= OUTPUT_CAP {
            r.output.remove(0);
        }
        r.output.push(line);
    }

    /// Replace `step`'s output (a stop's content).
    pub fn set_output(&mut self, step: Step, text: &str) {
        self.select(step.index());
        self.row_mut(step).output = text.lines().map(str::to_string).collect();
    }

    fn select(&mut self, i: usize) {
        if self.cursor != i {
            self.cursor = i;
            self.out_row = 0;
            self.out_scroll = 0;
            self.keys = ViewerKeys::default();
        }
    }

    /// The PR body's `## Testing` section: the command steps' results.
    pub fn testing_section(&self) -> String {
        let mut s = String::from("## Testing\n\n");
        for step in [Step::Tests, Step::Format, Step::PreCommit] {
            let r = self.row(step);
            let cmd = self
                .commands
                .as_ref()
                .map(|c| c.argv(step).join(" "))
                .unwrap_or_default();
            let what = match &r.state {
                State::Skipped(why) => format!("skipped ({why})"),
                st => {
                    if cmd.is_empty() {
                        st.label()
                    } else {
                        format!("{} (`{cmd}`)", st.label())
                    }
                }
            };
            s.push_str(&format!("- {}: {what}\n", step.label()));
        }
        s
    }

    /// One key. A y/N stop takes `y` / `n` / `Esc` and nothing else.
    pub fn handle_key(&mut self, key: &KeyEvent) -> Vec<Cmd> {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Vec::new();
        }
        if self.stop.is_some() {
            return match key.code {
                KeyCode::Char('y' | 'Y') => vec![Cmd::Answer(true)],
                KeyCode::Char('n' | 'N') | KeyCode::Esc => vec![Cmd::Answer(false)],
                _ => Vec::new(),
            };
        }
        self.message = None;
        match self.focus {
            Focus::Steps => self.steps_key(key.code),
            Focus::Output => self.output_key(key),
        }
    }

    fn steps_key(&mut self, code: KeyCode) -> Vec<Cmd> {
        let n = self.rows.len();
        match code {
            KeyCode::Esc | KeyCode::Char('q') => return vec![Cmd::Close],
            KeyCode::Char('j') | KeyCode::Down => self.select((self.cursor + 1).min(n - 1)),
            KeyCode::Char('k') | KeyCode::Up => self.select(self.cursor.saturating_sub(1)),
            KeyCode::Char('g') | KeyCode::Home => self.select(0),
            KeyCode::Char('G') | KeyCode::End => self.select(n - 1),
            KeyCode::Enter => return vec![Cmd::Next],
            KeyCode::Char('a') => {
                self.auto = true;
                return vec![Cmd::Next];
            }
            KeyCode::Char('r') => match self.reset_failed() {
                Some(_) => return vec![Cmd::Next],
                None => self.message = Some("nothing failed".into()),
            },
            KeyCode::Char('f') => {
                let at = self.rows[self.cursor].step;
                let step = if matches!(self.row(at).state, State::Failed(_)) {
                    Some(at)
                } else {
                    self.failed()
                };
                match step {
                    Some(s) => return vec![Cmd::Fix(s)],
                    None => self.message = Some("nothing failed to fix".into()),
                }
            }
            KeyCode::Char('s') => {
                if self.busy() {
                    self.message = Some("a step is running".into());
                } else if let Some(step) =
                    self.rows.iter().find(|r| !r.state.done()).map(|r| r.step)
                {
                    self.skip(step, "skipped by you");
                    self.select(step.index());
                }
            }
            KeyCode::Char('y') => match self.pr_url.clone() {
                Some(u) => return vec![Cmd::Copy(u)],
                None => self.message = Some("no PR yet".into()),
            },
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Tab => self.focus = Focus::Output,
            _ => {}
        }
        Vec::new()
    }

    fn output_key(&mut self, key: &KeyEvent) -> Vec<Cmd> {
        if let Some(q) = self.search.as_mut() {
            match key.code {
                KeyCode::Esc => self.search = None,
                KeyCode::Enter => {
                    let q = std::mem::take(q);
                    self.search = None;
                    if !q.is_empty() {
                        self.find(&q, self.search_back);
                        self.last_search = Some((q, self.search_back));
                    }
                }
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Char(c) => q.push(c),
                _ => {}
            }
            return Vec::new();
        }
        let at_left = self.keys.col == 0 && self.keys.sel.is_none() && !self.keys.is_pending();
        match key.code {
            KeyCode::Esc if self.keys.sel.is_none() => {
                self.focus = Focus::Steps;
                return Vec::new();
            }
            KeyCode::Char('h') | KeyCode::Left if at_left => {
                self.focus = Focus::Steps;
                return Vec::new();
            }
            KeyCode::Char('q') if !self.keys.is_pending() => return vec![Cmd::Close],
            _ => {}
        }
        let page = self.viewport.saturating_sub(1).max(1) as usize;
        let mut keys = std::mem::take(&mut self.keys);
        let mut row = self.out_row;
        let act = keys.key(key, &mut row, &self.rows[self.cursor].output, page);
        self.keys = keys;
        self.out_row = row;
        match act {
            ViewerAct::Yank { text, .. } => vec![Cmd::Copy(text)],
            ViewerAct::YankAll => vec![Cmd::Copy(self.rows[self.cursor].output.join("\n"))],
            ViewerAct::Search { back } => {
                self.search = Some(String::new());
                self.search_back = back;
                Vec::new()
            }
            ViewerAct::Next { back } => {
                if let Some((q, was_back)) = self.last_search.clone() {
                    self.find(&q, was_back != back);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// Move the output cursor to the next row matching `q` (smart case,
    /// wrapping), backward when `back`.
    fn find(&mut self, q: &str, back: bool) {
        let out = &self.rows[self.cursor].output;
        let n = out.len();
        if n == 0 {
            return;
        }
        let smart = q.chars().any(|c| c.is_uppercase());
        let needle = if smart {
            q.to_string()
        } else {
            q.to_lowercase()
        };
        let hit = |l: &str| {
            if smart {
                l.find(&needle)
            } else {
                l.to_lowercase().find(&needle)
            }
        };
        for d in 1..=n {
            let i = if back {
                (self.out_row + n - d % n) % n
            } else {
                (self.out_row + d) % n
            };
            if let Some(b) = hit(&out[i]) {
                self.out_row = i;
                self.keys.col = out[i][..b.min(out[i].len())].chars().count();
                return;
            }
        }
        self.message = Some(format!("not found: {q}"));
    }
}

/// Keys of the pipeline view (help modal + Here).
pub const KEYS: &[(&str, &str)] = &[
    ("Enter", "run the next step (writing steps stop first)"),
    (
        "a",
        "run all, stopping at stage / commit / push / PR and on a failure",
    ),
    ("r", "re-run the failed step"),
    ("f", "hand the failing step's output to the agent to fix"),
    ("s", "skip the next step"),
    ("y (stop)", "yes: stage / push as shown"),
    ("n / Esc (stop)", "no: stop here (Enter asks again)"),
    ("j / k", "select a step (its output on the right)"),
    (
        "l / Tab",
        "into the output (a read-only vim viewer; h at column 0 back)",
    ),
    ("y", "copy the PR URL"),
    (
        "Esc / q",
        "leave (the pipeline keeps its state; W reopens it)",
    ),
];

/// Draw the pipeline over the tab body.
pub fn render(p: &mut Pipeline, repo_name: &str, frame: &mut Frame, area: Rect) {
    kludge_tab_api::overlay::clear(frame, area);
    let v = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .split(area);
    let to = match p.through {
        ShipThrough::Commit => "commit",
        ShipThrough::Pr => "PR",
    };
    let files = if p.files.is_empty() {
        "modified files".to_string()
    } else {
        format!("{} file(s)", p.files.len())
    };
    let cmds = p
        .commands
        .as_ref()
        .map_or("resolving commands...".to_string(), |c| c.summary.clone());
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                format!(" ship: {repo_name} "),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightGreen)
                    .bold(),
            ),
            Span::styled(
                format!("  {files} through the {to}  "),
                Style::default().fg(Color::Gray),
            ),
            Span::styled(cmds, Style::default().fg(Color::DarkGray)),
        ])),
        v[0],
    );
    let h = Layout::horizontal([
        Constraint::Length(30.min(area.width / 2)),
        Constraint::Fill(1),
    ])
    .split(v[1]);
    render_steps(p, frame, h[0]);
    render_output(p, frame, h[1]);
    frame.render_widget(Paragraph::new(status_line(p)), v[2]);
}

fn pane(title: String, focused: bool) -> Block<'static> {
    let st = if focused {
        Style::default().fg(Color::LightGreen)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    Block::default()
        .borders(Borders::ALL)
        .border_style(st)
        .title(Span::styled(title, st))
}

fn render_steps(p: &Pipeline, frame: &mut Frame, area: Rect) {
    let block = pane(" steps ".into(), p.focus == Focus::Steps);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines: Vec<Line> = p
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let cur = i == p.cursor;
            let preparing = p.preparing == Some(r.step);
            let label = if preparing {
                "preparing".to_string()
            } else {
                r.state.label()
            };
            let color = match &r.state {
                _ if preparing => Color::LightYellow,
                State::Pending => Color::Gray,
                State::Running => Color::LightYellow,
                State::Ok(_) => Color::LightGreen,
                State::Failed(_) => Color::LightRed,
                State::Skipped(_) => Color::DarkGray,
            };
            let mut st = Style::default().fg(color);
            if cur {
                st = st.add_modifier(Modifier::REVERSED);
            }
            Line::from(vec![
                Span::styled(
                    if cur { ">" } else { " " },
                    Style::default().fg(Color::LightGreen).bold(),
                ),
                Span::styled(
                    format!(" {:<11}", r.step.label()),
                    Style::default().fg(Color::White),
                ),
                Span::styled(format!(" {label} "), st),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_output(p: &mut Pipeline, frame: &mut Frame, area: Rect) {
    let r = &p.rows[p.cursor];
    let cmd = p
        .commands
        .as_ref()
        .map(|c| c.argv(r.step).join(" "))
        .filter(|c| !c.is_empty())
        .map(|c| format!(" ({c})"))
        .unwrap_or_default();
    let block = pane(
        format!(" {}{cmd} ", r.step.label()),
        p.focus == Focus::Output,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    p.viewport = inner.height;
    let out = &p.rows[p.cursor].output;
    let h = inner.height as usize;
    if out.is_empty() {
        let note = match &r.state {
            State::Pending if p.preparing == Some(r.step) => "preparing...",
            State::Pending => "not run yet - Enter runs the next step, a runs all",
            State::Running => "running...",
            _ => "(no output)",
        };
        frame.render_widget(
            Paragraph::new(Span::styled(note, Style::default().fg(Color::DarkGray))),
            inner,
        );
        return;
    }
    // Steps focused: follow the tail. Output focused: the viewer cursor.
    let top = if p.focus == Focus::Steps {
        out.len().saturating_sub(h)
    } else {
        p.out_row = p.out_row.min(out.len() - 1);
        if p.out_row < p.out_scroll {
            p.out_scroll = p.out_row;
        } else if p.out_row >= p.out_scroll + h {
            p.out_scroll = p.out_row + 1 - h;
        }
        p.out_scroll
    };
    let sel = p.keys.row_range(p.out_row);
    let width = inner.width as usize;
    let lines: Vec<Line> = out
        .iter()
        .enumerate()
        .skip(top)
        .take(h)
        .map(|(i, l)| {
            let text: String = l
                .chars()
                .map(|c| if c == '\t' { ' ' } else { c })
                .take(width)
                .collect();
            let mut st = Style::default().fg(Color::Gray);
            if p.focus == Focus::Output && sel.is_some_and(|(a, b)| i >= a && i <= b) {
                st = st.bg(Color::Blue);
            }
            if p.focus == Focus::Output && i == p.out_row {
                let c = p.keys.col.min(text.chars().count());
                let (a, rest): (String, String) = (
                    text.chars().take(c).collect(),
                    text.chars().skip(c).collect(),
                );
                let mut it = rest.chars();
                let cur = it.next().map_or(" ".to_string(), |c| c.to_string());
                return Line::from(vec![
                    Span::styled(a, st),
                    Span::styled(cur, st.add_modifier(Modifier::REVERSED)),
                    Span::styled(it.collect::<String>(), st),
                ]);
            }
            Line::from(Span::styled(text, st))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn status_line(p: &Pipeline) -> Line<'static> {
    if let Some(stop) = &p.stop {
        return Line::from(vec![
            Span::styled(
                format!(" {} ", stop.prompt()),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightYellow)
                    .bold(),
            ),
            Span::raw("  "),
            Span::styled("y/N", Style::default().fg(Color::LightYellow).bold()),
        ]);
    }
    if let Some(q) = &p.search {
        return Line::from(Span::styled(
            format!(" {}{q}", if p.search_back { '?' } else { '/' }),
            Style::default().fg(Color::White).bold(),
        ));
    }
    if let Some(m) = &p.message {
        return Line::from(Span::styled(
            format!(" {m}"),
            Style::default().fg(Color::LightYellow),
        ));
    }
    let hints = if p.focus == Focus::Output {
        " vim motions  v/V y copy  / search  h (column 0) / Esc steps  q leave"
    } else if p.finished() {
        " done  y copy the PR URL  j/k step  l output  Esc leave"
    } else {
        " Enter next step  a run all  r re-run failed  f fix  s skip  j/k step  l output  Esc leave"
    };
    Line::from(Span::styled(hints, Style::default().fg(Color::DarkGray)))
}

// ---- worker side ---------------------------------------------------

/// Resolve the repo's commands: the cached profile, else derive one
/// (`[coder.ship]` -> heuristics -> markers; a few file reads, so not
/// cached: opening the view writes nothing). On the blocking pool.
pub async fn load_commands(repo: PathBuf, config: Arc<Config>, kv: Arc<dyn KvStore>) -> Commands {
    use kludge_agents::coder::{
        Coder,
        profile::{derive_profile, load_cached_profile},
    };
    let job = tokio::task::spawn_blocking(move || {
        let profile = match load_cached_profile(kv.as_ref(), &repo) {
            Some(p) => p,
            None => {
                let fallback = Coder::new(config.clone())
                    .resolve_test_command(&repo)
                    .command;
                derive_profile(&repo, &config.coder.ship, &fallback)
            }
        };
        let live = |c: &Option<kludge_agents::coder::profile::ResolvedCommand>| {
            c.as_ref()
                .filter(|c| !c.is_empty() && c.origin != "config:disabled")
                .map(|c| c.argv.clone())
                .unwrap_or_default()
        };
        Commands {
            test: profile.test.argv.clone(),
            format: live(&profile.format),
            pre_commit: live(&profile.pre_commit),
            summary: profile.summary_line(),
        }
    });
    job.await.unwrap_or_default()
}

/// Run `program args` in `repo`, sending each stdout / stderr line to
/// `emit` as it comes. `Ok` with the whole output on exit 0, else `Err`
/// with it.
pub async fn run_streamed(
    repo: &Path,
    program: &str,
    args: &[String],
    emit: impl Fn(String) + Send + Sync + Clone + 'static,
) -> Result<String, String> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut child = spawn_cmd(program)
        .args(args)
        .current_dir(repo)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("spawn {program}: {e}"))?;
    let all = Arc::new(std::sync::Mutex::new(String::new()));
    let mut readers = Vec::new();
    let out = child
        .stdout
        .take()
        .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>);
    let err = child
        .stderr
        .take()
        .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>);
    for stream in [out, err].into_iter().flatten() {
        let emit = emit.clone();
        let all = all.clone();
        readers.push(tokio::spawn(async move {
            let mut lines = BufReader::new(stream).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                {
                    let mut a = all.lock().unwrap_or_else(|e| e.into_inner());
                    a.push_str(&l);
                    a.push('\n');
                }
                emit(l);
            }
        }));
    }
    for r in readers {
        let _ = r.await;
    }
    let status = child
        .wait()
        .await
        .map_err(|e| format!("wait {program}: {e}"))?;
    let text = std::mem::take(&mut *all.lock().unwrap_or_else(|e| e.into_inner()));
    if status.success() {
        Ok(text)
    } else {
        Err(format!("{program} exited with {status}"))
    }
}

/// `git add -u` (every modified tracked file) or `git add -- <files>`.
pub fn stage_argv(files: &[String]) -> Vec<String> {
    if files.is_empty() {
        ops::argv(&["add", "-u"])
    } else {
        let mut a = ops::argv(&["add", "--"]);
        a.extend(files.iter().cloned());
        a
    }
}

/// `git push` (an upstream exists) or `git push -u <remote> <branch>`.
pub fn push_argv(remote: &str, branch: &str, set_upstream: bool) -> Vec<String> {
    if set_upstream {
        ops::argv(&["push", "-u", remote, branch])
    } else {
        ops::argv(&["push"])
    }
}

/// The commit draft's prompt: the branch, the last subjects (for style)
/// and the staged diff capped at [`DIFF_PROMPT_LINES`] lines.
pub fn commit_prompt(branch: &str, subjects: &str, diff: &str) -> String {
    let mut p = format!("Branch: {branch}\n");
    let subjects: Vec<&str> = subjects.lines().filter(|l| !l.trim().is_empty()).collect();
    if !subjects.is_empty() {
        p.push_str("Recent commit subjects (match their style):\n");
        for s in subjects {
            p.push_str(&format!("- {s}\n"));
        }
    }
    let total = diff.lines().count();
    p.push_str(&format!(
        "\nStaged diff ({} of {total} lines):\n",
        total.min(DIFF_PROMPT_LINES)
    ));
    for l in diff.lines().take(DIFF_PROMPT_LINES) {
        p.push_str(l);
        p.push('\n');
    }
    if total > DIFF_PROMPT_LINES {
        p.push_str(&format!("... ({} more lines)\n", total - DIFF_PROMPT_LINES));
    }
    p
}

/// The PR draft's prompt: the branch's commits and the diff summary.
pub fn pr_prompt(base: &str, head: &str, commits: &str, stat: &str) -> String {
    let mut p = format!("Pull request from {head} into {base}.\n\nCommits on the branch:\n");
    for c in commits.lines().filter(|l| !l.trim().is_empty()) {
        p.push_str(&format!("- {c}\n"));
    }
    p.push_str("\nDiff summary:\n");
    p.push_str(stat.trim_end());
    p.push('\n');
    p
}

/// The saved PR text: the title (first line that is not a `#` meta line)
/// and the body. `##` headings (the `## Testing` section) stay; a `#`
/// line (`# Merging into:` ...) and `<!--` lines go.
pub fn parse_pr_text(raw: &str) -> Result<(String, String), String> {
    let kept: Vec<&str> = raw
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("<!--") || (t.starts_with('#') && !t.starts_with("##")))
        })
        .collect();
    let i = kept
        .iter()
        .position(|l| !l.trim().is_empty())
        .ok_or("PR aborted (empty)")?;
    let title = kept[i].trim();
    if title.starts_with("##") {
        return Err("PR aborted (no title above the body)".into());
    }
    let body = kept[i + 1..].join("\n").trim().to_string();
    Ok((title.to_string(), body))
}

/// Fetch what a writing step's stop shows.
pub async fn prepare(step: Step, repo: PathBuf, files: Vec<String>) -> Result<Prepared, String> {
    let git = |args: &[&str]| {
        let args = ops::argv(args);
        let repo = repo.clone();
        async move { ops::run(&repo, &args, &[]).await }
    };
    match step {
        Step::Stage => {
            let status = git(&["status", "--short"]).await?;
            let what = if files.is_empty() {
                "y stages every modified tracked file (git add -u)".to_string()
            } else {
                format!("y stages: {}", files.join(" "))
            };
            let listing = if status.trim().is_empty() {
                format!("{what}\n\n(git status: clean)")
            } else {
                format!("{what}\n\ngit status --short:\n{}", status.trim_end())
            };
            Ok(Prepared::Stage { listing })
        }
        Step::Commit => {
            let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"])
                .await?
                .trim()
                .to_string();
            let diff = git(&["diff", "--cached"]).await?;
            if diff.trim().is_empty() {
                return Err("nothing staged - nothing to commit".into());
            }
            let subjects = git(&["log", "-5", "--format=%s"]).await.unwrap_or_default();
            Ok(Prepared::Commit {
                prompt: commit_prompt(&branch, &subjects, &diff),
                branch,
            })
        }
        Step::Push => {
            let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"])
                .await?
                .trim()
                .to_string();
            if branch == "HEAD" {
                return Err("detached HEAD - check out a branch to push".into());
            }
            let upstream = git(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])
                .await
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let remotes = git(&["remote"]).await?;
            let remote = remotes
                .lines()
                .find(|r| *r == "origin")
                .or_else(|| remotes.lines().next())
                .map(str::to_string)
                .ok_or("no remote to push to")?;
            Ok(match upstream {
                Some(up) => Prepared::Push {
                    remote: up.split('/').next().unwrap_or(&remote).to_string(),
                    branch,
                    set_upstream: false,
                },
                None => Prepared::Push {
                    remote,
                    branch,
                    set_upstream: true,
                },
            })
        }
        Step::Pr => {
            let head = git(&["rev-parse", "--abbrev-ref", "HEAD"])
                .await?
                .trim()
                .to_string();
            let base = git(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
                .await
                .ok()
                .and_then(|s| s.trim().strip_prefix("origin/").map(str::to_string))
                .unwrap_or_else(|| "main".into());
            let mut range_base = None;
            for cand in [format!("origin/{base}"), base.clone()] {
                if git(&["rev-parse", "--verify", "-q", &cand]).await.is_ok() {
                    range_base = Some(cand);
                    break;
                }
            }
            let (commits, stat) = match &range_base {
                Some(b) => (
                    git(&["log", "--format=%s", &format!("{b}..HEAD")])
                        .await
                        .unwrap_or_default(),
                    git(&["diff", "--stat", &format!("{b}...HEAD")])
                        .await
                        .unwrap_or_default(),
                ),
                None => (
                    git(&["log", "-20", "--format=%s"])
                        .await
                        .unwrap_or_default(),
                    String::new(),
                ),
            };
            Ok(Prepared::Pr {
                prompt: pr_prompt(&base, &head, &commits, &stat),
                base,
                head,
            })
        }
        _ => Err(format!("{} has no stop", step.label())),
    }
}

/// The prompt asking the agent to fix a failing step.
pub fn fix_prompt(p: &Pipeline, step: Step) -> String {
    let cmd = p
        .commands
        .as_ref()
        .map(|c| c.argv(step).join(" "))
        .unwrap_or_default();
    let out = &p.row(step).output;
    let tail: Vec<&str> = out
        .iter()
        .skip(out.len().saturating_sub(40))
        .map(String::as_str)
        .collect();
    format!(
        "agent Fix the failing {} step (`{cmd}`) in {}. The last lines of its output: {}",
        step.label(),
        p.repo.display(),
        tail.join(" | ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn steps_past_through_are_skipped_and_next_walks_in_order() {
        let mut p = Pipeline::new(1, "/r".into(), Vec::new(), ShipThrough::Commit);
        assert!(matches!(p.row(Step::Push).state, State::Skipped(_)));
        assert!(matches!(p.row(Step::Pr).state, State::Skipped(_)));
        assert_eq!(p.next_step(), Some(Step::Tests));
        p.start(Step::Tests);
        assert_eq!(p.next_step(), None, "running");
        p.finish(Step::Tests, false);
        assert_eq!(p.next_step(), None, "a failure blocks");
        assert_eq!(p.handle_key(&key('r')), vec![Cmd::Next]);
        assert_eq!(p.next_step(), Some(Step::Tests));
        p.start(Step::Tests);
        p.finish(Step::Tests, true);
        assert_eq!(p.next_step(), Some(Step::Format));
    }

    /// The viewer rule: the output pane answers `V j y`, `/` / `?` / `n`,
    /// `Y`; `i` does nothing; `h` at column 0 goes back to the steps.
    #[test]
    fn the_output_pane_is_a_vim_viewer() {
        let mut p = Pipeline::new(1, "/r".into(), Vec::new(), ShipThrough::Pr);
        for l in [
            "running 3 tests",
            "test a ... ok",
            "test b ... FAILED",
            "done",
        ] {
            p.push_output(Step::Tests, l.into());
        }
        assert!(
            p.handle_key(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE))
                .is_empty()
        );
        assert_eq!(p.focus, Focus::Output);
        let keys = |p: &mut Pipeline, s: &str| -> Vec<Cmd> {
            s.chars().flat_map(|c| p.handle_key(&key(c))).collect()
        };
        assert_eq!(
            keys(&mut p, "Vjy"),
            vec![Cmd::Copy("running 3 tests\ntest a ... ok".into())]
        );
        assert!(keys(&mut p, "i").is_empty());
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        keys(&mut p, "/failed");
        assert!(p.search.is_some());
        p.handle_key(&enter);
        assert_eq!(p.out_row, 2, "smart case: lowercase finds FAILED");
        keys(&mut p, "?test");
        p.handle_key(&enter);
        assert_eq!(p.out_row, 1);
        keys(&mut p, "n");
        assert_eq!(p.out_row, 0, "n keeps going back");
        assert_eq!(
            keys(&mut p, "Y"),
            vec![Cmd::Copy(
                "running 3 tests\ntest a ... ok\ntest b ... FAILED\ndone".into()
            )]
        );
        keys(&mut p, "0h");
        assert_eq!(p.focus, Focus::Steps);
    }

    #[test]
    fn a_stop_takes_only_y_n_and_esc() {
        let mut p = Pipeline::new(1, "/r".into(), Vec::new(), ShipThrough::Pr);
        p.stop = Some(Stop::Stage {
            listing: "M a".into(),
        });
        assert!(p.handle_key(&key('j')).is_empty());
        assert_eq!(p.handle_key(&key('y')), vec![Cmd::Answer(true)]);
        assert_eq!(
            p.handle_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            vec![Cmd::Answer(false)]
        );
    }

    #[test]
    fn the_testing_section_lists_the_command_steps() {
        let mut p = Pipeline::new(1, "/r".into(), Vec::new(), ShipThrough::Pr);
        p.commands = Some(Commands {
            test: vec!["just".into(), "test".into()],
            ..Default::default()
        });
        p.start(Step::Tests);
        p.finish(Step::Tests, true);
        p.skip(Step::Format, "no command");
        let t = p.testing_section();
        assert!(t.starts_with("## Testing\n"), "{t}");
        assert!(t.contains("- tests: ok "), "{t}");
        assert!(t.contains("(`just test`)"), "{t}");
        assert!(t.contains("- format: skipped (no command)"), "{t}");
    }

    #[test]
    fn prompts_cap_the_diff_and_carry_the_style() {
        let diff: String = (0..500).map(|i| format!("+l{i}\n")).collect();
        let p = commit_prompt("feat", "fix a\nadd b\n", &diff);
        assert!(p.contains("Branch: feat"));
        assert!(p.contains("- fix a\n- add b\n"));
        assert!(p.contains("+l399\n") && !p.contains("+l400\n"));
        assert!(p.contains("... (100 more lines)"));
        let pr = pr_prompt("main", "feat", "c1\nc2\n", " a | 1 +\n");
        assert!(pr.contains("from feat into main") && pr.contains("- c2"));
    }

    #[test]
    fn pr_text_keeps_the_testing_heading_and_drops_meta() {
        let raw = "# Merging into: main\n# From branch:  feat\n\nAdd x\n\nBody line\n\n## Testing\n\n- tests: ok\n";
        let (t, b) = parse_pr_text(raw).unwrap();
        assert_eq!(t, "Add x");
        assert!(
            b.starts_with("Body line") && b.contains("## Testing\n\n- tests: ok"),
            "{b}"
        );
        assert!(parse_pr_text("# Merging into: main\n\n## Testing\n- x\n").is_err());
        assert!(parse_pr_text("# Merging into: main\n").is_err());
    }

    #[test]
    fn argv_builders() {
        assert_eq!(stage_argv(&[]), ["add", "-u"]);
        assert_eq!(stage_argv(&["a.rs".into()]), ["add", "--", "a.rs"]);
        assert_eq!(
            push_argv("origin", "feat", true),
            ["push", "-u", "origin", "feat"]
        );
        assert_eq!(push_argv("origin", "feat", false), ["push"]);
    }
}
