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
//!
//! **Options** (`o` on the run question, [`RunPlan`]): iterations (the
//! whole list `n` times), a data file - CSV with a header row, or a JSON
//! array of objects - whose rows become `{{column}}` vars, one row per
//! iteration (so a data file sets the count), a delay between requests,
//! and bail (stop after the first failing step; the rest are skipped).
//! **Report**: `s` in the view writes the run as JUnit XML (`.xml`, one
//! `testcase` per step, `failure` with the failed checks) or JSON
//! (`.json`). `kludge http run <collection[/folder]>` runs the same
//! thing headless ([`run_headless`]) and exits 1 when a step failed.

use std::collections::BTreeMap;
use std::sync::{Arc, mpsc};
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
use kludge_tab_api::Form;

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
    /// 1-based; every row is 1 without iterations.
    pub iteration: usize,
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
    /// How many times the list runs.
    pub iterations: usize,
    /// Bail stopped the run after a failure.
    pub bailed: bool,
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

/// How a run goes: the [`Runner`]'s options (`o` on the run question,
/// or `kludge http run`'s flags).
#[derive(Clone, Debug, Default)]
pub(crate) struct RunPlan {
    /// The whole list this many times (at least 1); a data file's rows
    /// set it.
    pub iterations: usize,
    /// One var map per iteration (a data file's rows).
    pub data: Vec<BTreeMap<String, String>>,
    /// Between two requests.
    pub delay_ms: u64,
    /// Stop after the first failing step.
    pub bail: bool,
}

impl RunPlan {
    /// The iteration count: the data's rows, else `iterations` (>= 1).
    pub(crate) fn count(&self) -> usize {
        if self.data.is_empty() {
            self.iterations.max(1)
        } else {
            self.data.len()
        }
    }
}

/// A step's result: an error, failed checks or (with no checks) a 4xx /
/// 5xx fail it.
pub(crate) fn row_state(error: Option<&str>, status: Option<u16>, checks: &[Outcome]) -> RowState {
    match (error, status) {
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
    }
}

/// A data file's rows: CSV with a header row (`"` quoting, `""` an
/// escaped quote), or a JSON array of objects (non-string values as
/// JSON). Told apart by the first character.
pub(crate) fn parse_data(text: &str) -> Result<Vec<BTreeMap<String, String>>, String> {
    // A UTF-8 byte order mark (U+FEFF) is not data.
    let t = text
        .strip_prefix(|c: char| c as u32 == 0xFEFF)
        .unwrap_or(text)
        .trim();
    if t.starts_with('[') {
        let v: serde_json::Value =
            serde_json::from_str(t).map_err(|e| format!("data file (JSON): {e}"))?;
        let arr = v
            .as_array()
            .ok_or("data file (JSON): an array of objects")?;
        return arr
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let obj = row
                    .as_object()
                    .ok_or_else(|| format!("data file (JSON): row {} is not an object", i + 1))?;
                Ok(obj
                    .iter()
                    .map(|(k, v)| {
                        let s = match v {
                            serde_json::Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        (k.clone(), s)
                    })
                    .collect())
            })
            .collect();
    }
    let rows = parse_csv(t)?;
    let mut it = rows.into_iter();
    let header = it.next().ok_or("data file (CSV): empty")?;
    if header.iter().any(|h| h.trim().is_empty()) {
        return Err("data file (CSV): a header column has no name".into());
    }
    it.enumerate()
        .filter(|(_, r)| !(r.len() == 1 && r[0].is_empty()))
        .map(|(i, r)| {
            if r.len() != header.len() {
                return Err(format!(
                    "data file (CSV): row {} has {} column(s), the header {}",
                    i + 2,
                    r.len(),
                    header.len()
                ));
            }
            Ok(header.iter().map(|h| h.trim().to_string()).zip(r).collect())
        })
        .collect()
}

/// RFC 4180-ish CSV: rows of fields.
fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if quoted {
        return Err("data file (CSV): a quote is not closed".into());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && c != '\n' && c != '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

impl RunReport {
    /// JUnit XML: one `testsuite` (the run), a `testcase` per step
    /// (`classname` = collection/folder, `name` = `[iteration N] request`),
    /// `failure` with the failed checks, `error` for a send that failed,
    /// `skipped` for a step not run.
    pub(crate) fn junit(&self) -> String {
        let (_, failed) = self.tally();
        let errors = self
            .rows
            .iter()
            .filter(|r| r.state == RowState::Error)
            .count();
        let skipped = self
            .rows
            .iter()
            .filter(|r| {
                matches!(
                    r.state,
                    RowState::Skipped | RowState::Waiting | RowState::Running
                )
            })
            .count();
        let secs = |ms: u128| format!("{:.3}", ms as f64 / 1000.0);
        let total = secs(self.total_ms.unwrap_or(0));
        let title = xml_escape(&self.title);
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
            "<testsuites name=\"{title}\" tests=\"{}\" failures=\"{}\" errors=\"{errors}\" time=\"{total}\">\n",
            self.rows.len(),
            failed - errors
        ));
        out.push_str(&format!(
            "  <testsuite name=\"{title}\" tests=\"{}\" failures=\"{}\" errors=\"{errors}\" skipped=\"{skipped}\" time=\"{total}\">\n",
            self.rows.len(),
            failed - errors
        ));
        for r in &self.rows {
            let class = if r.key.1.is_empty() {
                r.key.0.clone()
            } else {
                format!("{}/{}", r.key.0, r.key.1)
            };
            let name = if self.iterations > 1 {
                format!("[iteration {}] {}", r.iteration, r.name)
            } else {
                r.name.clone()
            };
            out.push_str(&format!(
                "    <testcase classname=\"{}\" name=\"{}\" time=\"{}\"",
                xml_escape(&class),
                xml_escape(&name),
                secs(r.ms)
            ));
            let failed: Vec<&Outcome> = r.checks.iter().filter(|c| !c.pass).collect();
            match r.state {
                RowState::Pass => out.push_str("/>\n"),
                RowState::Error => out.push_str(&format!(
                    ">\n      <error message=\"{}\"/>\n    </testcase>\n",
                    xml_escape(r.error.as_deref().unwrap_or("error"))
                )),
                RowState::Fail => {
                    let msg = match (failed.first(), r.status) {
                        (Some(c), _) => format!("{} ({})", c.line, c.detail),
                        (None, Some(s)) => format!("status {s}"),
                        (None, None) => "failed".into(),
                    };
                    let body: Vec<String> = failed
                        .iter()
                        .map(|c| format!("{}: {}", c.line, c.detail))
                        .collect();
                    out.push_str(&format!(
                        ">\n      <failure message=\"{}\">{}</failure>\n    </testcase>\n",
                        xml_escape(&msg),
                        xml_escape(&body.join("\n"))
                    ));
                }
                _ => out.push_str(&format!(
                    ">\n      <skipped message=\"{}\"/>\n    </testcase>\n",
                    xml_escape(r.error.as_deref().unwrap_or("not run"))
                )),
            }
        }
        out.push_str("  </testsuite>\n</testsuites>\n");
        out
    }

    /// The run as JSON: title, totals, every step with its checks.
    pub(crate) fn json(&self) -> String {
        let (passed, failed) = self.tally();
        let rows: Vec<serde_json::Value> = self
            .rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "iteration": r.iteration,
                    "collection": r.key.0,
                    "folder": r.key.1,
                    "name": r.name,
                    "method": r.method,
                    "result": r.state.label(),
                    "status": r.status,
                    "ms": r.ms as u64,
                    "error": r.error,
                    "checks": r.checks.iter().map(|c| serde_json::json!({
                        "check": c.line,
                        "pass": c.pass,
                        "detail": c.detail,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        let v = serde_json::json!({
            "title": self.title,
            "iterations": self.iterations,
            "passed": passed,
            "failed": failed,
            "total_ms": self.total_ms.map(|t| t as u64),
            "cancelled": self.cancelled,
            "bailed": self.bailed,
            "steps": rows,
        });
        serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
    }

    /// The report for `path`: JSON for a `.json`, else JUnit XML.
    pub(crate) fn report_for(&self, path: &std::path::Path) -> String {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            self.json()
        } else {
            self.junit()
        }
    }

    /// Merge one message of the run task (the tab's `drain_run` and the
    /// headless runner share it).
    pub(crate) fn apply(&mut self, msg: &RunMsg) {
        match msg {
            RunMsg::Started(i) => {
                if let Some(r) = self.rows.get_mut(*i) {
                    r.state = RowState::Running;
                }
            }
            RunMsg::Row {
                i,
                status,
                ms,
                checks,
                error,
                ..
            } => {
                if let Some(r) = self.rows.get_mut(*i) {
                    r.state = row_state(error.as_deref(), *status, checks);
                    r.status = *status;
                    r.ms = *ms;
                    r.checks = checks.clone();
                    r.error = error.clone();
                }
            }
            RunMsg::Bailed(from) => {
                self.bailed = true;
                for r in self.rows.iter_mut().skip(*from) {
                    if matches!(r.state, RowState::Waiting | RowState::Running) {
                        r.state = RowState::Skipped;
                        r.error = Some("bail: the run stopped at a failure".into());
                    }
                }
            }
            RunMsg::Finished(total) => self.total_ms = Some(*total),
        }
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
    /// Bail: rows from this one on are not run.
    Bailed(usize),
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
            iterations: 1,
            bailed: false,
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

/// Run `jobs` `plan.count()` times in order (each iteration with its
/// data row's vars); each step's script var updates reach the next. Row
/// `it * jobs.len() + step` is a step's.
async fn run_all(tx: mpsc::Sender<RunMsg>, jobs: Vec<Option<SendJob>>, plan: RunPlan) {
    let t0 = Instant::now();
    let mut updates: Vec<(String, String)> = Vec::new();
    let n = jobs.len();
    let mut first = true;
    'iters: for it in 0..plan.count() {
        let row_vars = plan.data.get(it);
        let mut i = 0;
        let mut steps = 0;
        let max_steps = n.max(1) * MAX_STEPS_PER_REQUEST;
        while i < n && steps < max_steps {
            steps += 1;
            let Some(mut job) = jobs[i].clone() else {
                i += 1;
                continue;
            };
            if let Some(vars) = row_vars {
                for (k, v) in vars {
                    job.env_vars.insert(k.clone(), v.clone());
                }
            }
            for (k, v) in &updates {
                job.env_vars.insert(k.clone(), v.clone());
            }
            if !first && plan.delay_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(plan.delay_ms)).await;
            }
            first = false;
            let row = it * n + i;
            if tx.send(RunMsg::Started(row)).is_err() {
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
                            i: row,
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
                            i: row,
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
            let failed = match &msg {
                RunMsg::Row {
                    status,
                    checks,
                    error,
                    ..
                } => !matches!(row_state(error.as_deref(), *status, checks), RowState::Pass),
                _ => false,
            };
            if tx.send(msg).is_err() {
                return;
            }
            if plan.bail && failed {
                let _ = tx.send(RunMsg::Bailed(row + 1));
                break 'iters;
            }
            match next_step(&jobs, i, &flow) {
                Some(next) => i = next,
                None => break,
            }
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

    /// `y` on the run question: once, no options.
    pub(crate) fn start_run(&mut self, t: TreeTarget) {
        self.start_run_with(t, RunPlan::default());
    }

    /// `o` on the run question: the options form.
    pub(crate) fn ask_run_options(&mut self, t: TreeTarget) {
        let form = Form::new(format!("run {}", self.run_label(&t)), "run")
            .field("iterations", "1")
            .field("data file (CSV / JSON, empty = none)", "")
            .field("delay between requests (ms)", "0")
            .field("bail on the first failure (y/n)", "n");
        self.popup = Some(crate::popup::Popup::Form {
            form,
            kind: crate::popup::FormKind::RunOptions(t),
        });
    }

    /// The options form's Enter: parse it (the data file read relative to
    /// the session's directory) and run.
    pub(crate) fn submit_run_options(&mut self, form: &Form, t: TreeTarget) -> Result<(), String> {
        let iterations: usize = form
            .value(0)
            .trim()
            .parse()
            .ok()
            .filter(|n| (1..=10_000).contains(n))
            .ok_or("iterations: a number from 1 to 10000")?;
        let delay_ms: u64 = match form.value(2).trim() {
            "" => 0,
            d => d
                .parse()
                .map_err(|_| format!("delay `{d}`: milliseconds"))?,
        };
        let bail = matches!(
            form.value(3).trim().to_ascii_lowercase().as_str(),
            "y" | "yes" | "true" | "on" | "1"
        );
        let data = match form.value(1).trim() {
            "" => Vec::new(),
            p => read_data_file(&self.ctx.cwd().join(p))?,
        };
        if !form.value(1).trim().is_empty() && data.is_empty() {
            return Err("the data file has no rows".into());
        }
        self.start_run_with(
            t,
            RunPlan {
                iterations,
                data,
                delay_ms,
                bail,
            },
        );
        Ok(())
    }

    /// Snapshot every step of `t`: `(title, rows for one iteration, jobs)`.
    fn run_steps(&self, t: &TreeTarget) -> Option<(String, Vec<RunRow>, Vec<Option<SendJob>>)> {
        let (col, title, reqs) = self.run_scope(t)?;
        let cname = self.collections[col].name.clone();
        let mut rows = Vec::with_capacity(reqs.len());
        let mut jobs = Vec::with_capacity(reqs.len());
        for &ri in &reqs {
            let r = &self.collections[col].requests[ri];
            let ws = r.method.eq_ignore_ascii_case("WS");
            rows.push(RunRow {
                iteration: 1,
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
        Some((title, rows, jobs))
    }

    /// Start a run of `t` as `plan` says.
    pub(crate) fn start_run_with(&mut self, t: TreeTarget, plan: RunPlan) {
        let Some((title, step_rows, jobs)) = self.run_steps(&t) else {
            return;
        };
        let iterations = plan.count();
        let rows = expand_rows(&step_rows, iterations);
        if self.runner.runs.len() >= MAX_RUNS {
            self.runner.runs.remove(0);
        }
        let n = rows.len();
        self.runner.runs.push(RunReport {
            title: title.clone(),
            rows,
            total_ms: None,
            cancelled: false,
            iterations,
            bailed: false,
            started: Instant::now(),
        });
        let run = self.runner.runs.len() - 1;
        self.runner.view = Some(RunView { run, cursor: 0 });
        let (tx, rx) = mpsc::channel();
        let task = self.rt.spawn(run_all(tx, jobs, plan));
        self.runner.abort = Some(task.abort_handle());
        self.runner.rx = Some(rx);
        let times = if iterations > 1 {
            format!(" x {iterations}")
        } else {
            String::new()
        };
        self.set_status(
            format!(
                "running {} request(s){times} in {title} | Esc cancels",
                n / iterations.max(1)
            ),
            StatusKind::Info,
        );
    }

    /// `s` in the run view: the report form.
    fn ask_run_report(&mut self, run: usize) {
        let Some(r) = self.runner.runs.get(run) else {
            return;
        };
        let stem: String = r
            .title
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let form = Form::new("save the run report (.xml JUnit, .json)", "save")
            .field("path", &format!("run-{stem}.xml"));
        self.popup = Some(crate::popup::Popup::Form {
            form,
            kind: crate::popup::FormKind::RunReport(run),
        });
    }

    /// The report form's Enter: write it on a thread (never over a file).
    pub(crate) fn submit_run_report(&mut self, form: &Form, run: usize) -> Result<(), String> {
        let raw = form.value(0).trim();
        if raw.is_empty() {
            return Err("a path, please".into());
        }
        let report = self.runner.runs.get(run).ok_or("that run is gone")?;
        let path = self.ctx.cwd().join(raw);
        let text = report.report_for(&path);
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("kludge-http-save".into())
            .spawn(move || {
                let _ = tx.send(crate::response::write_new(&path, &text));
            })
            .map_err(|e| format!("save: {e}"))?;
        self.resp_io = Some(rx);
        Ok(())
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
            report.apply(&msg);
            match msg {
                RunMsg::Started(_) | RunMsg::Bailed(_) => {}
                RunMsg::Row {
                    i,
                    url,
                    headers,
                    env_updates,
                    oauth,
                    ..
                } => {
                    let key = report.rows.get(i).map(|r| r.key.clone());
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
                    let (p, f) = report.tally();
                    let bailed = if report.bailed { " (bailed)" } else { "" };
                    let msg = format!(
                        "run {}: {p} passed, {f} failed{bailed} | {total} ms",
                        report.title
                    );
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
            KeyCode::Char('s') => {
                let run = v.run;
                if running && run == latest {
                    self.set_status(
                        "the run is still going: s saves it once it ends".into(),
                        StatusKind::Info,
                    );
                } else {
                    self.ask_run_report(run);
                }
            }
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
        let iters = if report.iterations > 1 {
            format!(
                "{} request(s) x {} iterations",
                report.rows.len() / report.iterations,
                report.iterations
            )
        } else {
            format!("{} request(s)", report.rows.len())
        };
        let bailed = if report.bailed { " | bailed" } else { "" };
        let title = format!(
            " run {} | {iters} | {pass} passed {fail} failed{bailed} | {total} | run {}/{} ",
            report.title,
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
        let it_col = report.iterations > 1;
        let mut lines: Vec<Line<'static>> = vec![Line::styled(
            format!(
                " {:<3} {}{:<7} {:<7} {:<24} {:<7} {:<9} checks",
                "#",
                if it_col { "iter " } else { "" },
                "result",
                "method",
                "request",
                "status",
                "time"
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
                    if it_col {
                        format!("{:<5}", r.iteration)
                    } else {
                        String::new()
                    },
                    dim,
                ),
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
            format!(" j/k row  Enter open  H/L run  s save report  {esc}  gr reopens"),
            dim,
        ));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

/// `step_rows` repeated `n` times, each copy numbered.
fn expand_rows(step_rows: &[RunRow], n: usize) -> Vec<RunRow> {
    (1..=n.max(1))
        .flat_map(|it| {
            step_rows.iter().cloned().map(move |mut r| {
                r.iteration = it;
                r
            })
        })
        .collect()
}

/// A data file (at most 16 MB), parsed.
fn read_data_file(path: &std::path::Path) -> Result<Vec<BTreeMap<String, String>>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("data file {}: {e}", path.display()))?;
    if meta.len() > 16 * 1024 * 1024 {
        return Err(format!("data file {}: over 16 MB", path.display()));
    }
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("data file {}: {e}", path.display()))?;
    parse_data(&text)
}

/// What `kludge http run` asks for.
#[derive(Clone, Debug, Default)]
pub struct HeadlessRun {
    /// `collection` or `collection/folder/sub` (names, any case).
    pub target: String,
    /// The HTTP profile (`{{KEY}}`, cookies); empty = `local`.
    pub profile: String,
    /// A CSV / JSON data file (relative to `cwd`).
    pub data: Option<std::path::PathBuf>,
    pub iterations: usize,
    pub delay_ms: u64,
    pub bail: bool,
    /// Relative paths (the data file, scripts' `bru.cwd()`) resolve here.
    pub cwd: std::path::PathBuf,
    /// `[http.providers]`: the providers collection's shared variable
    /// comes from here when the collection's copy is empty.
    pub providers: Option<kludge_config::ProvidersConfig>,
}

/// A finished headless run.
pub struct HeadlessOutcome {
    report: RunReport,
}

impl HeadlessOutcome {
    /// `(passed, failed)`.
    pub fn tally(&self) -> (usize, usize) {
        self.report.tally()
    }

    /// 0 when every step passed, 1 otherwise (and for an empty run).
    pub fn exit_code(&self) -> i32 {
        let (p, f) = self.tally();
        i32::from(f > 0 || p == 0)
    }

    /// The report for `path` (`.json` = JSON, else JUnit XML).
    pub fn report_for(&self, path: &std::path::Path) -> String {
        self.report.report_for(path)
    }

    /// A plain table for the terminal: a line per step, failures under it.
    pub fn text(&self) -> String {
        let r = &self.report;
        let mut out = String::new();
        for row in &r.rows {
            let it = if r.iterations > 1 {
                format!("[{}] ", row.iteration)
            } else {
                String::new()
            };
            let status = row.status.map_or("-".to_string(), |s| s.to_string());
            out.push_str(&format!(
                "{:<5} {it}{:<7} {:<32} {:<4} {:>6} ms\n",
                row.state.label(),
                row.method,
                row.name,
                status,
                row.ms
            ));
            if let Some(e) = &row.error {
                out.push_str(&format!("      {e}\n"));
            }
            for c in row.checks.iter().filter(|c| !c.pass) {
                out.push_str(&format!("      x {}  {}\n", c.line, c.detail));
            }
        }
        let (p, f) = r.tally();
        out.push_str(&format!(
            "run {}: {p} passed, {f} failed{} | {} ms\n",
            r.title,
            if r.bailed { " (bailed)" } else { "" },
            r.total_ms.unwrap_or(0)
        ));
        out
    }
}

/// Run `opts.target` headless on `rt` against the store `kv`: the same
/// steps, scripts, checks, iterations, data and bail as the tab's runner.
/// Nothing is written back (no cookie jar or profile update), except
/// a token preset's token: the shared cache (`http/oauth_tokens`) as on
/// any send, so the next run - or the tab - reuses it.
pub fn run_headless(
    kv: Arc<dyn kludge_storage::KvStore>,
    rt: tokio::runtime::Handle,
    opts: &HeadlessRun,
) -> Result<HeadlessOutcome, String> {
    let tab = crate::headless::open_tab(
        kv,
        rt.clone(),
        &crate::headless::HeadlessReq {
            profile: opts.profile.clone(),
            cwd: opts.cwd.clone(),
            providers: opts.providers.clone(),
            ..crate::headless::HeadlessReq::default()
        },
    )?;
    let target = tab.resolve_run_target(&opts.target)?;
    let data = match &opts.data {
        Some(p) => {
            let rows = read_data_file(&opts.cwd.join(p))?;
            if rows.is_empty() {
                return Err(format!("data file {}: no rows", p.display()));
            }
            rows
        }
        None => Vec::new(),
    };
    let plan = RunPlan {
        iterations: opts.iterations.max(1),
        data,
        delay_ms: opts.delay_ms,
        bail: opts.bail,
    };
    let (title, step_rows, jobs) = tab
        .run_steps(&target)
        .ok_or_else(|| format!("nothing to run in {}", opts.target))?;
    if jobs.is_empty() {
        return Err(format!("nothing to run in {title}"));
    }
    let iterations = plan.count();
    let mut report = RunReport {
        title,
        rows: expand_rows(&step_rows, iterations),
        total_ms: None,
        cancelled: false,
        iterations,
        bailed: false,
        started: Instant::now(),
    };
    let (tx, rx) = mpsc::channel();
    rt.block_on(run_all(tx, jobs, plan));
    while let Ok(msg) = rx.try_recv() {
        report.apply(&msg);
    }
    Ok(HeadlessOutcome { report })
}

/// The miss line for profile `name` among `names` (the headless verbs'
/// `--profile`, `kludge --tab http --profile`).
pub(crate) fn no_profile(name: &str, names: &[String]) -> String {
    format!("no profile `{name}` (there are: {})", names.join(", "))
}

impl HttpTab {
    /// Load every profile now and make `name` the HTTP profile (the
    /// headless runner; the tab loads off-thread).
    pub(crate) fn load_profiles_now(&mut self, name: &str) -> Result<(), String> {
        let all = self
            .env_store
            .load_all()
            .map_err(|e| format!("profiles: {e}"))?;
        if !all.iter().any(|p| p.name == name) {
            let names: Vec<String> = all.iter().map(|p| p.name.clone()).collect();
            return Err(no_profile(name, &names));
        }
        self.envs = all.into_iter().map(crate::Env::from_profile).collect();
        self.env_active = name.to_string();
        self.app_profile = name.to_string();
        self.env_ready = true;
        self.resolve_active_env();
        Ok(())
    }

    /// `collection` or `collection/folder/...` as a tree target (names
    /// matched exactly, then in any case).
    pub(crate) fn resolve_run_target(&self, target: &str) -> Result<TreeTarget, String> {
        let t = target.trim().trim_matches('/');
        let col = self.collection_of_path(t)?;
        let c = &self.collections[col];
        let rest = t[c.name.len().min(t.len())..].trim_start_matches('/');
        if rest.is_empty() {
            return Ok(TreeTarget::Collection(col));
        }
        let folder = c
            .folders
            .iter()
            .find(|f| *f == rest)
            .or_else(|| c.folders.iter().find(|f| f.eq_ignore_ascii_case(rest)))
            .ok_or_else(|| format!("no folder `{rest}` in {}", c.name))?;
        Ok(TreeTarget::Folder(col, folder.clone()))
    }

    /// The collection a `collection[/...]` path starts with (trimmed of
    /// `/`): the longest name that prefixes it, exact, then in any case.
    pub(crate) fn collection_of_path(&self, t: &str) -> Result<usize, String> {
        // The longest collection name that prefixes the target wins (a
        // collection name may hold a `/`).
        let pick = |exact: bool| {
            self.collections
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    let (n, t) = if exact {
                        (c.name.clone(), t.to_string())
                    } else {
                        (c.name.to_lowercase(), t.to_lowercase())
                    };
                    t == n || t.starts_with(&format!("{n}/"))
                })
                .max_by_key(|(_, c)| c.name.len())
                .map(|(i, _)| i)
        };
        pick(true).or_else(|| pick(false)).ok_or_else(|| {
            let names: Vec<&str> = self.collections.iter().map(|c| c.name.as_str()).collect();
            format!("no collection `{t}` (there are: {})", names.join(", "))
        })
    }
}

#[cfg(test)]
mod plan_tests {
    use super::*;

    #[test]
    fn data_files_parse_as_csv_or_json() {
        let rows = parse_data("id,name\n1,\"Ada, L\"\n2,\"say \"\"hi\"\"\"\n").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["name"], "Ada, L");
        assert_eq!(rows[1]["name"], "say \"hi\"");
        let rows = parse_data(r#"[{"id": 1, "name": "x", "ok": true}]"#).unwrap();
        assert_eq!(
            (rows[0]["id"].as_str(), rows[0]["ok"].as_str()),
            ("1", "true")
        );
        assert!(parse_data("a,b\n1\n").is_err());
        assert!(parse_data("[1]").is_err());
        assert!(parse_data("a\n\"open\n").is_err());
        // A trailing newline / blank line adds no row.
        assert_eq!(parse_data("a\n1\n\n").unwrap().len(), 1);
    }

    #[test]
    fn a_plan_counts_its_iterations() {
        let mut p = RunPlan::default();
        assert_eq!(p.count(), 1);
        p.iterations = 4;
        assert_eq!(p.count(), 4);
        p.data = vec![BTreeMap::new(); 3];
        assert_eq!(p.count(), 3);
    }
}
