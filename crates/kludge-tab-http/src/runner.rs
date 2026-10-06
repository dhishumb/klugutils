//! The runner: `Enter` on a collection or folder in the tree (after a
//! `y/n`) runs every request in it, in tree order, on one tokio task.
//!
//! Each step is a full send (`execute`: pre scripts, send, post scripts
//! and tests, the Assert sub-tab's checks; script `test(...)` results
//! are rows of the checks) with the step's inheritance applied; a
//! script's `set_vars` reach the steps after it (and the profile, when
//! the row lands). `bru.setNextRequest(name)` jumps to that request (by
//! name, the first match in the run; its row is overwritten), `null` or
//! `bru.runner.stopExecution()` ends the run; a run takes at most
//! `MAX_STEPS_PER_REQUEST` steps per request, so a loop ends. Rows arrive over a channel merged in `poll`; `Esc`
//! aborts the task. A step passes when it got a response and every check
//! passed - with no checks, when the status is below 400.
//!
//! ```text
//! +- run api/users | 3 request(s) | 2 passed 1 failed | total 412 ms | run 2/2 -+
//! | #   result  method  request              status  time      checks          |
//! | 1   PASS    GET     list users           200     120 ms    2/2             |
//! | 2   FAIL    POST    create user          500      80 ms    0/1             |
//! |       x status == 201  got 500                                             |
//! | 3   ...     GET     get user                                               |
//! ```
//!
//! Results are kept per run for the session (the last `MAX_RUNS`):
//! `H` / `L` walk them, `gr` reopens the view. The view draws over the
//! request and response panes and has the keys while it is open.

use std::sync::mpsc;
use std::time::Instant;

use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::asserts::{self, Outcome};
use crate::scripts::Flow;
use crate::tree::{TreeTarget, parent_of};
use crate::{
    Collection, HttpTab, METHODS, Pane, Prompt, SendJob, SendMsg, SidebarRef, StatusKind, execute,
    method_color,
};

/// Runs kept per session.
const MAX_RUNS: usize = 20;
/// `setNextRequest` loops end after this many steps per request.
const MAX_STEPS_PER_REQUEST: usize = 10;

/// Where a step is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowState {
    Waiting,
    Running,
    Pass,
    Fail,
    Error,
    Skipped,
}

impl RowState {
    fn label(self) -> &'static str {
        match self {
            RowState::Waiting => "...",
            RowState::Running => "run",
            RowState::Pass => "PASS",
            RowState::Fail => "FAIL",
            RowState::Error => "ERR",
            RowState::Skipped => "skip",
        }
    }

    fn color(self) -> Color {
        match self {
            RowState::Pass => Color::LightGreen,
            RowState::Fail | RowState::Error => Color::LightRed,
            RowState::Running => Color::LightYellow,
            _ => Color::DarkGray,
        }
    }
}

/// One step of a run.
#[derive(Clone, Debug)]
pub(crate) struct RunRow {
    pub name: String,
    pub method: String,
    /// `(collection, folder, name)`: `Enter` opens it.
    pub key: (String, String, String),
    pub state: RowState,
    pub status: Option<u16>,
    pub ms: u128,
    pub checks: Vec<Outcome>,
    pub error: Option<String>,
}

/// One run's results.
#[derive(Clone, Debug)]
pub(crate) struct RunReport {
    /// `api` or `api/users`.
    pub title: String,
    pub rows: Vec<RunRow>,
    /// Set when the run is over.
    pub total_ms: Option<u128>,
    pub cancelled: bool,
    started: Instant,
}

impl RunReport {
    /// `(passed, failed)` so far.
    pub(crate) fn tally(&self) -> (usize, usize) {
        let pass = self
            .rows
            .iter()
            .filter(|r| r.state == RowState::Pass)
            .count();
        let fail = self
            .rows
            .iter()
            .filter(|r| matches!(r.state, RowState::Fail | RowState::Error))
            .count();
        (pass, fail)
    }
}

/// What the run task reports.
pub(crate) enum RunMsg {
    Started(usize),
    Row {
        i: usize,
        status: Option<u16>,
        ms: u128,
        checks: Vec<Outcome>,
        error: Option<String>,
        url: String,
        headers: Vec<(String, String)>,
        env_updates: Vec<(String, String)>,
        /// Boxed: rare, and it would make every row twice the size.
        oauth: Option<Box<(crate::AuthSrc, Result<crate::oauth::Refreshed, String>)>>,
    },
    Finished(u128),
}

/// The view over the request / response panes.
pub(crate) struct RunView {
    pub run: usize,
    pub cursor: usize,
}

/// The tab's runs.
pub(crate) struct Runner {
    pub runs: Vec<RunReport>,
    pub view: Option<RunView>,
    rx: Option<mpsc::Receiver<RunMsg>>,
    abort: Option<tokio::task::AbortHandle>,
    /// The last redraw asked for the view's "so far" counter.
    ticked: Instant,
}

impl Runner {
    pub(crate) fn new() -> Self {
        Runner {
            runs: Vec::new(),
            view: None,
            rx: None,
            abort: None,
            ticked: Instant::now(),
        }
    }

    /// A finished run of `rows`, shown (the glyph guard's).
    pub(crate) fn show_sample(&mut self, title: String, rows: Vec<RunRow>) {
        self.runs.push(RunReport {
            title,
            rows,
            total_ms: Some(126),
            cancelled: false,
            started: Instant::now(),
        });
        self.view = Some(RunView {
            run: self.runs.len() - 1,
            cursor: 0,
        });
    }

    /// A run is in flight.
    pub(crate) fn running(&self) -> bool {
        self.rx.is_some()
    }
}

/// Indexes of the requests under `root` (`""` = the whole collection) in
/// tree order: each folder's subfolders first, then its requests.
pub(crate) fn requests_in_order(c: &Collection, root: &str) -> Vec<usize> {
    fn level(c: &Collection, parent: &str, out: &mut Vec<usize>) {
        for f in &c.folders {
            if parent_of(f) == parent {
                level(c, f, out);
            }
        }
        for (i, r) in c.requests.iter().enumerate() {
            if r.folder == parent {
                out.push(i);
            }
        }
    }
    let mut out = Vec::new();
    level(c, root, &mut out);
    out
}

/// Where a run goes after step `i`: the next step, a named one, or the end.
fn next_step(jobs: &[Option<SendJob>], i: usize, flow: &Flow) -> Option<usize> {
    match flow {
        Flow::Next => Some(i + 1),
        Flow::Stop => None,
        Flow::Goto(name) => {
            let named = |exact: bool| {
                jobs.iter().position(|j| {
                    j.as_ref().is_some_and(|j| {
                        if exact {
                            j.name == *name
                        } else {
                            j.name.eq_ignore_ascii_case(name)
                        }
                    })
                })
            };
            named(true).or_else(|| named(false)).or(Some(i + 1))
        }
    }
}

/// Run `jobs` in order; each step's script var updates reach the next.
async fn run_all(tx: mpsc::Sender<RunMsg>, jobs: Vec<Option<SendJob>>) {
    let t0 = Instant::now();
    let mut updates: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    let mut steps = 0;
    let max_steps = jobs.len().max(1) * MAX_STEPS_PER_REQUEST;
    while i < jobs.len() && steps < max_steps {
        steps += 1;
        let Some(mut job) = jobs[i].clone() else {
            i += 1;
            continue;
        };
        for (k, v) in &updates {
            job.env_vars.insert(k.clone(), v.clone());
        }
        if tx.send(RunMsg::Started(i)).is_err() {
            return;
        }
        let t = Instant::now();
        let (msg, flow) = match execute(job, None).await {
            SendMsg::Done {
                response,
                env_updates,
                oauth,
                flow,
                ..
            } => {
                updates.extend(env_updates.iter().cloned());
                (
                    RunMsg::Row {
                        i,
                        status: Some(response.status),
                        ms: response.elapsed_ms,
                        checks: response.checks,
                        error: None,
                        url: response.url,
                        headers: response.headers,
                        env_updates,
                        oauth: oauth.map(Box::new),
                    },
                    flow,
                )
            }
            SendMsg::Error {
                message,
                env_updates,
                oauth,
                flow,
                ..
            } => {
                updates.extend(env_updates.iter().cloned());
                (
                    RunMsg::Row {
                        i,
                        status: None,
                        ms: t.elapsed().as_millis(),
                        checks: Vec::new(),
                        error: Some(message),
                        url: String::new(),
                        headers: Vec::new(),
                        env_updates,
                        oauth: oauth.map(Box::new),
                    },
                    flow,
                )
            }
            _ => {
                i += 1;
                continue;
            }
        };
        if tx.send(msg).is_err() {
            return;
        }
        match next_step(&jobs, i, &flow) {
            Some(n) => i = n,
            None => break,
        }
    }
    let _ = tx.send(RunMsg::Finished(t0.elapsed().as_millis()));
}

impl HttpTab {
    /// The requests `t` would run: `(title, request indexes)`.
    fn run_scope(&self, t: &TreeTarget) -> Option<(usize, String, Vec<usize>)> {
        let (col, root) = match t {
            TreeTarget::Collection(c) => (*c, String::new()),
            TreeTarget::Folder(c, f) => (*c, f.clone()),
            TreeTarget::Request(..) => return None,
        };
        let c = self.collections.get(col)?;
        let title = if root.is_empty() {
            c.name.clone()
        } else {
            format!("{}/{root}", c.name)
        };
        Some((col, title, requests_in_order(c, &root)))
    }

    /// `Enter` on a collection / folder: ask first (`y` runs).
    pub(crate) fn ask_run(&mut self, t: TreeTarget) {
        if self.runner.running() {
            self.set_status(
                "a run is going: gr shows it, Esc there cancels it".into(),
                StatusKind::Info,
            );
            return;
        }
        match self.run_scope(&t) {
            Some((_, title, reqs)) if reqs.is_empty() => {
                self.set_status(format!("nothing to run in {title}"), StatusKind::Info)
            }
            Some(_) => self.prompt = Some(Prompt::Run(t)),
            None => {}
        }
    }

    /// The footer's run question.
    pub(crate) fn run_label(&self, t: &TreeTarget) -> String {
        match self.run_scope(t) {
            Some((_, title, reqs)) => format!("{} request(s) in {title}", reqs.len()),
            None => String::new(),
        }
    }

    /// `y` on the run question: snapshot every step and start the task.
    pub(crate) fn start_run(&mut self, t: TreeTarget) {
        let Some((col, title, reqs)) = self.run_scope(&t) else {
            return;
        };
        let cname = self.collections[col].name.clone();
        let mut rows = Vec::with_capacity(reqs.len());
        let mut jobs = Vec::with_capacity(reqs.len());
        for &ri in &reqs {
            let r = &self.collections[col].requests[ri];
            let ws = r.method.eq_ignore_ascii_case("WS");
            rows.push(RunRow {
                name: r.name.clone(),
                method: r.method.clone(),
                key: (cname.clone(), r.folder.clone(), r.name.clone()),
                state: if ws {
                    RowState::Skipped
                } else {
                    RowState::Waiting
                },
                status: None,
                ms: 0,
                checks: Vec::new(),
                error: ws.then(|| "WebSocket: not run".to_string()),
            });
            jobs.push((!ws).then(|| self.job_for(Some(col), r)));
        }
        if self.runner.runs.len() >= MAX_RUNS {
            self.runner.runs.remove(0);
        }
        self.runner.runs.push(RunReport {
            title: title.clone(),
            rows,
            total_ms: None,
            cancelled: false,
            started: Instant::now(),
        });
        let run = self.runner.runs.len() - 1;
        self.runner.view = Some(RunView { run, cursor: 0 });
        let (tx, rx) = mpsc::channel();
        let task = self.rt.spawn(run_all(tx, jobs));
        self.runner.abort = Some(task.abort_handle());
        self.runner.rx = Some(rx);
        self.set_status(
            format!("running {} request(s) in {title} | Esc cancels", reqs.len()),
            StatusKind::Info,
        );
    }

    /// `Esc` in the view while it runs.
    fn cancel_run(&mut self) {
        if let Some(a) = self.runner.abort.take() {
            a.abort();
        }
        self.runner.rx = None;
        if let Some(r) = self.runner.runs.last_mut() {
            r.cancelled = true;
            r.total_ms = Some(r.started.elapsed().as_millis());
            for row in r.rows.iter_mut() {
                if matches!(row.state, RowState::Waiting | RowState::Running) {
                    row.state = RowState::Skipped;
                    row.error = Some("cancelled".into());
                }
            }
            let (p, f) = r.tally();
            let msg = format!("run {} cancelled: {p} passed, {f} failed", r.title);
            self.set_status(msg, StatusKind::Info);
        }
    }

    /// Merge the run's rows (from `poll`). Returns whether any arrived.
    pub(crate) fn drain_run(&mut self) -> bool {
        let mut any = false;
        while let Some(rx) = self.runner.rx.as_ref() {
            let msg = match rx.try_recv() {
                Ok(m) => m,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.runner.rx = None;
                    self.runner.abort = None;
                    break;
                }
            };
            any = true;
            let Some(report) = self.runner.runs.last_mut() else {
                break;
            };
            match msg {
                RunMsg::Started(i) => {
                    if let Some(r) = report.rows.get_mut(i) {
                        r.state = RowState::Running;
                    }
                }
                RunMsg::Row {
                    i,
                    status,
                    ms,
                    checks,
                    error,
                    url,
                    headers,
                    env_updates,
                    oauth,
                } => {
                    let key = report.rows.get(i).map(|r| r.key.clone());
                    if let Some(r) = report.rows.get_mut(i) {
                        r.state = match (&error, status) {
                            (Some(_), _) => RowState::Error,
                            (None, _) if !checks.is_empty() => {
                                if checks.iter().all(|c| c.pass) {
                                    RowState::Pass
                                } else {
                                    RowState::Fail
                                }
                            }
                            (None, Some(s)) if s < 400 => RowState::Pass,
                            _ => RowState::Fail,
                        };
                        r.status = status;
                        r.ms = ms;
                        r.checks = checks;
                        r.error = error;
                    }
                    if !url.is_empty() {
                        self.apply_set_cookies(&url, &headers);
                    }
                    self.apply_env_updates(env_updates);
                    if oauth.is_some() {
                        let at = key.and_then(|(c, f, n)| {
                            let col = self.collections.iter().position(|x| x.name == c)?;
                            let ri = self.collections[col]
                                .requests
                                .iter()
                                .position(|r| r.folder == f && r.name == n)?;
                            Some((col, ri))
                        });
                        if at.is_some() {
                            self.apply_oauth_result(oauth.map(|b| *b), at);
                        }
                    }
                }
                RunMsg::Finished(total) => {
                    report.total_ms = Some(total);
                    let (p, f) = report.tally();
                    let msg = format!("run {}: {p} passed, {f} failed | {total} ms", report.title);
                    self.runner.rx = None;
                    self.runner.abort = None;
                    self.set_status(
                        msg,
                        if f > 0 {
                            StatusKind::Error
                        } else {
                            StatusKind::Info
                        },
                    );
                }
            }
        }
        any
    }

    /// While a run shows: a redraw every 250 ms for its counter.
    pub(crate) fn run_tick(&mut self) -> bool {
        if self.runner.running()
            && self.runner.view.is_some()
            && self.runner.ticked.elapsed() >= std::time::Duration::from_millis(250)
        {
            self.runner.ticked = Instant::now();
            return true;
        }
        false
    }

    /// `gr`: the latest run's view.
    pub(crate) fn open_runs(&mut self) {
        match self.runner.runs.len() {
            0 => self.set_status(
                "no runs yet: Enter on a folder or collection in the tree runs it".into(),
                StatusKind::Info,
            ),
            n => {
                self.runner.view = Some(RunView {
                    run: n - 1,
                    cursor: 0,
                })
            }
        }
    }

    /// A key while the run view is open (it takes them all).
    pub(crate) fn run_view_key(&mut self, code: KeyCode) {
        let n_runs = self.runner.runs.len();
        let latest = n_runs.saturating_sub(1);
        let running = self.runner.running();
        let Some(v) = self.runner.view.as_mut() else {
            return;
        };
        let rows = self.runner.runs.get(v.run).map_or(0, |r| r.rows.len());
        match code {
            KeyCode::Esc if running && v.run == latest => self.cancel_run(),
            KeyCode::Esc | KeyCode::Char('q') => self.runner.view = None,
            KeyCode::Char('j') | KeyCode::Down => {
                v.cursor = (v.cursor + 1).min(rows.saturating_sub(1))
            }
            KeyCode::Char('k') | KeyCode::Up => v.cursor = v.cursor.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => v.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => v.cursor = rows.saturating_sub(1),
            KeyCode::Char('H') if v.run > 0 => {
                v.run -= 1;
                v.cursor = 0;
            }
            KeyCode::Char('L') if v.run + 1 < n_runs => {
                v.run += 1;
                v.cursor = 0;
            }
            KeyCode::Enter => {
                let key = self
                    .runner
                    .runs
                    .get(v.run)
                    .and_then(|r| r.rows.get(v.cursor))
                    .map(|r| r.key.clone());
                let target = key.and_then(|(col, folder, name)| {
                    self.resolve_key(&crate::tree::RefKey::Request { col, folder, name })
                });
                match target {
                    Some(SidebarRef::Request { col, req }) => {
                        self.runner.view = None;
                        self.open_request_tab(col, req);
                        self.focused = Pane::Request;
                    }
                    _ => self.set_status("that request is gone".into(), StatusKind::Error),
                }
            }
            _ => {}
        }
    }

    /// The run table, over the request and response panes.
    pub(crate) fn render_runs(&self, frame: &mut Frame, area: Rect) {
        let Some(v) = &self.runner.view else { return };
        let Some(report) = self.runner.runs.get(v.run) else {
            return;
        };
        let (pass, fail) = report.tally();
        let total = match (report.total_ms, report.cancelled) {
            (Some(ms), true) => format!("cancelled at {ms} ms"),
            (Some(ms), false) => format!("total {ms} ms"),
            (None, _) => format!("{:.1} s so far", report.started.elapsed().as_secs_f64()),
        };
        let title = format!(
            " run {} | {} request(s) | {pass} passed {fail} failed | {total} | run {}/{} ",
            report.title,
            report.rows.len(),
            v.run + 1,
            self.runner.runs.len()
        );
        let border = if fail > 0 {
            Color::LightRed
        } else if report.total_ms.is_some() {
            Color::LightGreen
        } else {
            Color::LightYellow
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(border));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let h = inner.height as usize;
        let dim = Style::default().fg(Color::DarkGray);
        let mut lines: Vec<Line<'static>> = vec![Line::styled(
            format!(
                " {:<3} {:<7} {:<7} {:<24} {:<7} {:<9} checks",
                "#", "result", "method", "request", "status", "time"
            ),
            dim.bold(),
        )];
        // Rows with their failure lines, scrolled to keep the cursor's in
        // view (the footer takes one row).
        let mut body: Vec<(usize, Line<'static>)> = Vec::new();
        for (i, r) in report.rows.iter().enumerate() {
            let (p, n) = asserts::tally(&r.checks);
            let checks = if n > 0 {
                format!("{p}/{n}")
            } else {
                "-".into()
            };
            let status = r.status.map_or("-".to_string(), |s| s.to_string());
            let time = if matches!(
                r.state,
                RowState::Waiting | RowState::Running | RowState::Skipped
            ) {
                "-".to_string()
            } else {
                format!("{} ms", r.ms)
            };
            let name: String = if r.name.chars().count() > 24 {
                r.name.chars().take(21).chain("...".chars()).collect()
            } else {
                r.name.clone()
            };
            let method = METHODS
                .iter()
                .find(|m| m.eq_ignore_ascii_case(&r.method))
                .copied()
                .unwrap_or("GET");
            let mut line = Line::from(vec![
                Span::raw(format!(" {:<3} ", i + 1)),
                Span::styled(
                    format!("{:<7} ", r.state.label()),
                    Style::default().fg(r.state.color()).bold(),
                ),
                Span::styled(
                    format!("{method:<7} "),
                    Style::default().fg(method_color(method)),
                ),
                Span::raw(format!("{name:<24} ")),
                Span::raw(format!("{status:<7} ")),
                Span::styled(
                    format!("{time:<9} "),
                    Style::default().fg(Color::LightYellow),
                ),
                Span::raw(checks),
            ]);
            if i == v.cursor {
                line = line.style(Style::default().add_modifier(Modifier::REVERSED));
            }
            body.push((i, line));
            if let Some(e) = &r.error {
                body.push((
                    i,
                    Line::styled(format!("       {e}"), Style::default().fg(Color::LightRed)),
                ));
            }
            for c in r.checks.iter().filter(|c| !c.pass) {
                body.push((
                    i,
                    Line::from(vec![
                        Span::styled("       x ", Style::default().fg(Color::LightRed)),
                        Span::raw(c.line.clone()),
                        Span::styled(format!("  {}", c.detail), dim),
                    ]),
                ));
            }
        }
        let room = h.saturating_sub(2);
        let cur_at = body.iter().position(|(i, _)| *i == v.cursor).unwrap_or(0);
        let start = (cur_at + 1).saturating_sub(room);
        lines.extend(body.into_iter().skip(start).take(room).map(|(_, l)| l));
        while lines.len() + 1 < h {
            lines.push(Line::raw(""));
        }
        let esc = if self.runner.running() && v.run + 1 == self.runner.runs.len() {
            "Esc cancel"
        } else {
            "Esc/q close"
        };
        lines.push(Line::styled(
            format!(" j/k row  Enter open  H/L run  {esc}  gr reopens"),
            dim,
        ));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}
