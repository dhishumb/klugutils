//! Cloud tab: browse Valkey, S3 and DynamoDB with the active profile's
//! credentials. Addon crate behind the `tab-cloud` feature on
//! `kludge-core` (default-on); `TabRole::Other`.
//!
//! ```text
//!  1 Valkey   2 S3   3 DynamoDB                                   read-only
//! + buckets  2 ---+ s3://logs/2024/  3 ----+ s3://logs/config.json  L1/4 -+
//! | assets        | 01/                    | 41 B  application/json  ...  |
//! | logs          | 02/                    | {                            |
//! |               | index.json      1.2 KB |   "level": "info",           |
//! +---------------+------------------------+------------------------------+
//!  profile:dev  region:us-east-1  creds:static  | last note or error
//! ```
//!
//! The shape: a view strip (`1` / `2` / `3`), three panes per view
//! (`views/`: left list, middle list, detail; `[` / `]` move between
//! them), a status row. Keys are handled on the session thread and never
//! block: a [`jobs::Job`] runs on the shared runtime (credentials fetched
//! through the session's [`auth::CredCache`] first), and its result -
//! and a long job's progress - comes back through a channel drained in
//! [`Tab::poll`]. `render` only draws.
//!
//! The login is automatic: `poll` (which the shell runs for the tab in
//! front only) starts the credential fetch on a worker as soon as the
//! profile is loaded and no valid set is resident - on entering the tab,
//! after a profile change, and again when under [`auth::REFRESH_MARGIN`]
//! remains - and the views' first listing waits for it.

pub mod auth;
pub mod aws;
pub mod check;
pub mod detail;
pub mod dynamo;
pub mod export;
pub mod jobs;
pub mod mock;
pub mod s3;
pub mod valkey;
pub mod views;
pub mod window;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use kludge_storage::{EnvProfile, EnvStore, KvStore};
use kludge_tab_api::{
    ChatContext, Clip, Form, FormOutcome, HelpSection, SessionCtx, Tab, profile_grid,
};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use serde_json::Value;
use tokio::runtime::Handle;

use crate::auth::{
    AuthError, CloudEnv, CredCache, CredInfo, CredStore, CredentialSource, source_in,
};
use crate::aws::Access;
use crate::detail::DetailAct;
use crate::dynamo::TableStore;
use crate::export::{ExportForm, FormKey};
use crate::jobs::{Job, Outcome, ViewId};
use crate::s3::ObjectStore;
use crate::valkey::KvBrowser;
use crate::views::dynamo::DynamoView;
use crate::views::s3::S3View;
use crate::views::valkey::ValkeyView;
use crate::views::{Act, Focus, FormKind, View};
use crate::window::{Prompt, sanitize};

/// The three clients the tab talks to (real ones, or mocks in tests).
#[derive(Clone)]
pub struct Backends {
    pub kv: Arc<dyn KvBrowser>,
    pub s3: Arc<dyn ObjectStore>,
    pub ddb: Arc<dyn TableStore>,
}

impl Backends {
    /// The real clients (nothing connects until a job runs).
    pub fn real() -> Self {
        Self {
            kv: Arc::new(valkey::RealValkey::default()),
            s3: Arc::new(s3::RealS3),
            ddb: Arc::new(dynamo::RealDynamo),
        }
    }
}

/// The machine's clipboard (in the server process, as the other tabs).
pub struct SystemClip;

impl Clip for SystemClip {
    fn get(&mut self) -> Result<String, String> {
        arboard::Clipboard::new()
            .and_then(|mut c| c.get_text())
            .map_err(|e| e.to_string())
    }
    fn set(&mut self, text: &str) -> Result<(), String> {
        arboard::Clipboard::new()
            .and_then(|mut c| c.set_text(text.to_string()))
            .map_err(|e| e.to_string())
    }
}

/// What a worker sends back.
struct Done {
    view: ViewId,
    /// The `env_epoch` the job started in: a result from before a
    /// profile switch is dropped.
    epoch: u64,
    /// A long job's progress: more is coming (`loading` stays).
    partial: bool,
    /// The job loaded the middle pane (`Base::paging` clears).
    page: bool,
    /// The job was an export (its cancel flag clears).
    export: bool,
    result: Result<Outcome, String>,
    auth: Option<AuthError>,
    cred: Option<CredInfo>,
}

/// Sends a failure if the worker is dropped before it answered (a
/// panic in a client), so the view never spins on "loading" forever.
struct Reply {
    tx: mpsc::Sender<Done>,
    view: ViewId,
    epoch: u64,
    page: bool,
    export: bool,
    sent: bool,
}

impl Reply {
    fn send(mut self, d: Done) {
        self.sent = true;
        let _ = self.tx.send(d);
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if !self.sent {
            let _ = self.tx.send(Done {
                view: self.view,
                epoch: self.epoch,
                partial: false,
                page: self.page,
                export: self.export,
                result: Err("the request failed (worker stopped)".into()),
                auth: None,
                cred: None,
            });
        }
    }
}

/// A profile load: the name asked for and what the store said.
type EnvLoad = (String, Result<Option<EnvProfile>, String>);

/// A login's answer: the `env_epoch` it started in, and the result.
type LoginDone = (u64, Result<CredInfo, AuthError>);

/// The popup the tab has up, if any.
enum Mode {
    Normal,
    Form {
        kind: FormKind,
        form: Form,
    },
    /// `y` runs `job` (a write, or an export over an existing file).
    Confirm {
        msg: String,
        job: Job,
    },
    /// `s`: the export chooser.
    Export(ExportForm),
}

/// What the refused-write message says.
pub const READ_ONLY: &str = "read-only: set [cloud] allow_writes = true to write";

/// `G` stops loading pages after this many more rows (`G` again goes on).
pub const LOAD_ALL_MAX: usize = 100_000;

/// Tab 8: Valkey / S3 / DynamoDB.
pub struct CloudTab {
    rt: Handle,
    ctx: SessionCtx,
    store: Option<EnvStore>,
    backends: Backends,
    creds: Arc<CredCache>,
    profile: String,
    env: Option<CloudEnv>,
    env_rx: Option<mpsc::Receiver<EnvLoad>>,
    env_wanted: bool,
    env_gen: u64,
    /// Tests: the env was installed; the store is not read.
    env_pinned: bool,
    /// Bumped when the views start over (a new profile or new keys).
    env_epoch: u64,
    source: Option<Arc<dyn CredentialSource>>,
    /// [`CredCache::print`] of `env` for `source` (computed once per env).
    print: String,
    /// The login running on a worker (`poll` starts it).
    login_rx: Option<mpsc::Receiver<LoginDone>>,
    /// The last login failed (`AuthError::Failed`): the status says so.
    login_error: Option<String>,
    /// No automatic login until `R` or a profile change (it failed).
    login_hold: bool,
    /// No automatic login before this time, for these inputs (`print`)
    /// and this logout generation: the last login's set enters the
    /// refresh margin then - or, for a set shorter-lived than the
    /// margin, expires then. Without it a short token would log in on
    /// every poll.
    auto_after: Option<(String, u64, SystemTime)>,
    allow_writes: bool,
    /// `[cloud] value_search_max_keys`.
    value_search_max: usize,
    /// The running export's cancel flag (`Esc`).
    export_cancel: Option<Arc<AtomicBool>>,
    view: ViewId,
    valkey: ValkeyView,
    s3: S3View,
    dynamo: DynamoView,
    tx: mpsc::Sender<Done>,
    rx: mpsc::Receiver<Done>,
    error: Option<String>,
    note: Option<String>,
    /// Why credentials can't be had (`NotConfigured` from the source).
    auth_note: Option<String>,
    cred_info: Option<CredInfo>,
    mode: Mode,
    clip: Box<dyn Clip>,
}

impl CloudTab {
    /// The tab over the shared store (profiles are read from it), the
    /// shared runtime and this session's ctx. Does no I/O.
    pub fn new(kv: Arc<dyn KvStore>, rt: Handle, ctx: &SessionCtx) -> Self {
        let mut t = Self::with_parts(
            Some(EnvStore::new(kv.clone())),
            rt,
            ctx,
            Backends::real(),
            Box::new(SystemClip),
        );
        t.creds = Arc::new(CredCache::new().with_store(CredStore::new(kv)));
        t
    }

    /// The tab over explicit parts (tests: mocks and an in-memory clip).
    pub fn with_parts(
        store: Option<EnvStore>,
        rt: Handle,
        ctx: &SessionCtx,
        backends: Backends,
        clip: Box<dyn Clip>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            rt,
            ctx: ctx.clone(),
            store,
            backends,
            creds: Arc::new(CredCache::new()),
            profile: String::new(),
            env: None,
            env_rx: None,
            env_wanted: false,
            env_gen: 0,
            env_pinned: false,
            env_epoch: 0,
            source: None,
            print: String::new(),
            login_rx: None,
            login_error: None,
            login_hold: false,
            auto_after: None,
            allow_writes: false,
            value_search_max: kludge_config::CloudConfig::default().value_search_max_keys,
            export_cancel: None,
            view: ViewId::Valkey,
            valkey: ValkeyView::default(),
            s3: S3View::default(),
            dynamo: DynamoView::default(),
            tx,
            rx,
            error: None,
            note: None,
            auth_note: None,
            cred_info: None,
            mode: Mode::Normal,
            clip,
        }
    }

    /// Tests and the glyph guard: use `backends` and `env` (the store is
    /// no longer read), every view back to its start.
    #[doc(hidden)]
    pub fn install_for_tests(&mut self, backends: Backends, env: CloudEnv) {
        self.backends = backends;
        self.env_pinned = true;
        self.env_rx = None;
        self.env_wanted = false;
        self.profile = env.profile.clone();
        self.adopt_env(env);
    }

    /// Tests: use `cache` for credentials (a moving clock, a store).
    #[doc(hidden)]
    pub fn set_cred_cache(&mut self, cache: Arc<CredCache>) {
        self.creds = cache;
    }

    /// Tests and the glyph guard: forget what is in memory, keeping the
    /// store (what a restart, or a second session, starts from).
    #[doc(hidden)]
    pub fn forget_resident_creds(&mut self) {
        self.creds = Arc::new(self.creds.fresh_copy());
        self.cred_info = None;
        self.auto_after = None;
    }

    /// A login is running on a worker.
    pub fn logging_in(&self) -> bool {
        self.login_rx.is_some()
    }

    /// Tests: `[cloud] allow_writes`.
    #[doc(hidden)]
    pub fn set_allow_writes(&mut self, on: bool) {
        self.allow_writes = on;
    }

    /// Jobs in flight across the views.
    pub fn in_flight(&self) -> usize {
        ViewId::ALL
            .iter()
            .map(|&v| self.view_ref(v).base().loading)
            .sum()
    }

    /// The view in front.
    pub fn active_view(&self) -> ViewId {
        self.view
    }

    /// Rows the active view's middle list built on the last frame (the
    /// windowing check) and how many it holds.
    pub fn list_rows(&self) -> (usize, usize) {
        let p = &self.view_ref(self.view).base().mid;
        (p.built, p.rows.len())
    }

    /// The pane with the keys in the view in front.
    pub fn focus(&self) -> Focus {
        self.view_ref(self.view).base().focus
    }

    /// Rows the detail built on the last frame, and its lines (tests).
    pub fn detail_rows(&self) -> Option<(usize, usize)> {
        let d = self.view_ref(self.view).base().detail.as_ref()?;
        Some((d.view.built.get(), d.doc().lines()))
    }

    /// A list pane's `(cursor, top)` in the view in front (tests).
    pub fn pane_state(&self, f: Focus) -> Option<(usize, usize)> {
        self.view_ref(self.view)
            .base()
            .pane(f)
            .map(|p| (p.cursor, p.top))
    }

    /// Tests: `[cloud] value_search_max_keys`.
    #[doc(hidden)]
    pub fn set_value_search_max(&mut self, n: usize) {
        self.value_search_max = n;
    }

    /// The status row's text (tests).
    pub fn status_text(&self) -> String {
        self.status_line()
    }

    fn view_ref(&self, v: ViewId) -> &dyn View {
        match v {
            ViewId::Valkey => &self.valkey,
            ViewId::S3 => &self.s3,
            ViewId::Dynamo => &self.dynamo,
        }
    }

    fn view_mut(&mut self, v: ViewId) -> &mut dyn View {
        match v {
            ViewId::Valkey => &mut self.valkey,
            ViewId::S3 => &mut self.s3,
            ViewId::Dynamo => &mut self.dynamo,
        }
    }

    // ------------------------------------------------------------ profile

    fn load_env(&mut self) {
        let Some(store) = self.store.clone() else {
            self.env_wanted = false;
            let env = CloudEnv::new(self.profile.clone(), Vec::new(), Vec::new());
            self.adopt_env(env);
            return;
        };
        self.env_wanted = false;
        self.env_gen = kludge_storage::env_generation();
        let name = self.profile.clone();
        let (tx, rx) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("kludge-cloud-env".into())
            .spawn(move || {
                let r = store.load(&name).map_err(|e| e.to_string());
                let _ = tx.send((name, r));
            });
        match started {
            Ok(_) => self.env_rx = Some(rx),
            Err(e) => self.error = Some(format!("profile load: {e}")),
        }
    }

    fn merge_env(&mut self) -> bool {
        let Some(rx) = &self.env_rx else {
            return false;
        };
        let (name, r) = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.env_rx = None;
                return false;
            }
        };
        self.env_rx = None;
        if name != self.profile {
            // A switch landed meanwhile; its own load is wanted.
            self.env_wanted = true;
            return false;
        }
        match r {
            Ok(p) => {
                let env = p
                    .map(|p| CloudEnv::from_profile(&p))
                    .unwrap_or_else(|| CloudEnv::new(name, Vec::new(), Vec::new()));
                self.adopt_env(env);
            }
            Err(e) => self.error = Some(format!("profile {name}: {e}")),
        }
        true
    }

    /// Take `env`; when anything this tab reads changed, start over (a
    /// new account or target: every list re-reads).
    fn adopt_env(&mut self, env: CloudEnv) {
        let same = self.env.as_ref().is_some_and(|old| {
            old.profile == env.profile
                && old.fingerprint(auth::PROFILE_KEYS) == env.fingerprint(auth::PROFILE_KEYS)
        });
        self.source = source_in(&env, self.ctx.cwd());
        self.print = self
            .source
            .as_ref()
            .map(|s| CredCache::print(&env, &**s))
            .unwrap_or_default();
        self.env = Some(env);
        if !same {
            self.env_epoch += 1;
            self.valkey = ValkeyView::default();
            self.s3 = S3View::default();
            self.dynamo = DynamoView::default();
            self.auth_note = None;
            self.cred_info = None;
            self.error = None;
            self.login_rx = None;
            self.login_error = None;
            self.login_hold = false;
            self.auto_after = None;
        }
    }

    // ------------------------------------------------------------ login

    /// Start the login on a worker when the profile has a source and no
    /// valid set is resident (on entering the tab, after a profile
    /// change, and once under the refresh margin). Returns whether it
    /// started one.
    fn ensure_login(&mut self) -> bool {
        let (Some(env), Some(source)) = (self.env.clone(), self.source.clone()) else {
            return false;
        };
        if self.login_rx.is_some()
            || self.login_hold
            || self.creds.resident(&env.profile, &self.print).is_some()
        {
            return false;
        }
        if let Some((print, generation, at)) = &self.auto_after
            && *print == self.print
            && *generation == kludge_storage::cloud_creds_generation()
            && self.creds.now() < *at
        {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        let cache = self.creds.clone();
        let epoch = self.env_epoch;
        self.rt.spawn(async move {
            let r = cache.get(&env, &*source).await.map(|c| c.info());
            let _ = tx.send((epoch, r));
        });
        self.login_rx = Some(rx);
        true
    }

    /// Take the login's answer, if it is in.
    fn merge_login(&mut self) -> bool {
        let Some(rx) = &self.login_rx else {
            return false;
        };
        let r = match rx.try_recv() {
            Ok((epoch, _)) if epoch != self.env_epoch => {
                self.login_rx = None;
                return true;
            }
            Ok((_, r)) => r,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Err(AuthError::Failed(
                "the login stopped (worker failed)".into(),
            )),
        };
        self.login_rx = None;
        match r {
            Ok(info) => {
                let now = self.creds.now();
                self.auto_after = info.expires_at.map(|e| {
                    let refresh = e.checked_sub(auth::REFRESH_MARGIN).unwrap_or(e);
                    let at = if refresh > now { refresh } else { e };
                    (
                        self.print.clone(),
                        kludge_storage::cloud_creds_generation(),
                        at,
                    )
                });
                self.cred_info = Some(info);
                self.auth_note = None;
                self.login_error = None;
                if self
                    .error
                    .as_deref()
                    .is_some_and(|e| e.starts_with("credentials: "))
                {
                    self.error = None;
                }
            }
            Err(AuthError::NotConfigured(m)) => {
                self.login_hold = true;
                self.auth_note = Some(m);
            }
            Err(e) => {
                self.login_hold = true;
                self.login_error = Some(e.to_string());
                self.error = Some(e.to_string());
            }
        }
        true
    }

    /// Does `v`'s listing need AWS credentials with this profile?
    fn view_needs_creds(&self, v: ViewId) -> bool {
        match v {
            ViewId::Valkey => self
                .env
                .as_ref()
                .and_then(|e| valkey::target_from_env(e).ok())
                .is_some_and(|t| t.iam.is_some()),
            _ => true,
        }
    }

    // ------------------------------------------------------------ jobs

    /// Start `job` on the runtime.
    fn run(&mut self, job: Job) {
        let Some(env) = self.env.clone() else {
            self.note = Some("loading the profile...".into());
            return;
        };
        if job.is_write() && !self.allow_writes {
            self.error = Some(READ_ONLY.into());
            return;
        }
        let source = if job.needs_creds(&env) {
            match &self.source {
                Some(s) => Some(s.clone()),
                None => {
                    self.error = Some(format!(
                        "no credentials in profile {}: see the keys listed",
                        env.profile
                    ));
                    return;
                }
            }
        } else {
            None
        };
        let view = job.view();
        let page = job.is_page();
        let export = matches!(job, Job::Export { .. });
        let base = self.view_mut(view).base_mut();
        base.loading += 1;
        if page {
            base.paging = true;
        }
        let epoch = self.env_epoch;
        let reply = Reply {
            tx: self.tx.clone(),
            view,
            epoch,
            page,
            export,
            sent: false,
        };
        let progress_tx = Mutex::new(self.tx.clone());
        let backends = self.backends.clone();
        let cache = self.creds.clone();
        let cwd = self.ctx.cwd_buf();
        self.rt.spawn(async move {
            let mut done = Done {
                view,
                epoch,
                partial: false,
                page,
                export,
                result: Err(String::new()),
                auth: None,
                cred: None,
            };
            let creds = match source {
                Some(src) => match cache.get(&env, &*src).await {
                    Ok(c) => {
                        done.cred = Some(c.info());
                        Some(c)
                    }
                    Err(e) => {
                        done.result = Err(e.to_string());
                        done.auth = Some(e);
                        reply.send(done);
                        return;
                    }
                },
                None => None,
            };
            let access = Access { env, creds };
            let progress = move |o: Outcome| {
                let tx = progress_tx.lock().unwrap_or_else(|e| e.into_inner());
                let _ = tx.send(Done {
                    view,
                    epoch,
                    partial: true,
                    page: false,
                    export: false,
                    result: Ok(o),
                    auth: None,
                    cred: None,
                });
            };
            done.result = jobs::execute(job, &backends, &access, &cwd, &progress).await;
            reply.send(done);
        });
    }

    fn merge_done(&mut self, d: Done) {
        if d.epoch != self.env_epoch {
            // Started under another profile (the views were reset).
            return;
        }
        let base = self.view_mut(d.view).base_mut();
        if !d.partial {
            base.loading = base.loading.saturating_sub(1);
            if d.page {
                base.paging = false;
            }
        }
        if let Some(info) = d.cred {
            self.cred_info = Some(info);
            self.auth_note = None;
        }
        match d.result {
            Ok(Outcome::Written(msg)) => {
                self.error = None;
                self.note = Some(msg);
                let act = self.view_mut(d.view).refresh(Focus::Middle);
                self.act(act);
            }
            Ok(Outcome::Progress(msg)) => self.note = Some(msg),
            Ok(Outcome::Exported(msg)) => {
                self.export_cancel = None;
                self.error = None;
                self.note = Some(msg);
            }
            Ok(Outcome::ExportExists { view, spec, path }) => {
                let cancel = Arc::new(AtomicBool::new(false));
                self.export_cancel = None;
                self.mode = Mode::Confirm {
                    msg: format!("{} exists: overwrite it?", path.display()),
                    job: Job::Export {
                        view,
                        spec,
                        path,
                        overwrite: true,
                        cancel,
                    },
                };
            }
            Ok(o) => {
                if !d.partial {
                    self.error = None;
                }
                let follow = self.view_mut(d.view).merge(o);
                self.act(follow);
                if d.page {
                    self.continue_load_all(d.view);
                }
            }
            Err(e) => {
                if let Some(AuthError::NotConfigured(m)) = &d.auth {
                    self.auth_note = Some(m.clone());
                }
                let base = self.view_mut(d.view).base_mut();
                if d.page {
                    base.load_all = false;
                }
                if let Some(det) = base.detail.as_mut()
                    && det.loading
                {
                    det.error(&e);
                }
                if d.export {
                    self.export_cancel = None;
                }
                self.error = Some(e);
            }
        }
    }

    /// `G` keeps loading: the next page once this one is in.
    fn continue_load_all(&mut self, v: ViewId) {
        let view = self.view_mut(v);
        let base = view.base();
        if !base.load_all || base.paging {
            return;
        }
        if base.mid.rows.len() >= base.load_until {
            let n = base.mid.rows.len();
            view.base_mut().load_all = false;
            self.note = Some(format!("stopped at {n} rows: G loads more"));
            return;
        }
        view.base_mut().mid.home(true);
        match view.next_page() {
            Some(job) => self.run(job),
            None => view.base_mut().load_all = false,
        }
    }

    /// The middle cursor reached the end: load the next page (once).
    fn maybe_more(&mut self) {
        let view = self.view_mut(self.view);
        let base = view.base();
        if base.focus != Focus::Middle || base.paging || !base.mid.at_end() {
            return;
        }
        if let Some(job) = view.next_page() {
            self.run(job);
        }
    }

    // ------------------------------------------------------------ keys

    fn act(&mut self, a: Act) {
        match a {
            Act::None => {}
            Act::Run(job) => self.run(job),
            Act::Copy(text) => self.copy(&text, &format!("{} bytes", text.len())),
            Act::Note(n) => {
                self.error = None;
                self.note = Some(n)
            }
            Act::Confirm { msg, job } => {
                if !job.is_write() || self.allow_writes {
                    self.mode = Mode::Confirm { msg, job };
                } else {
                    self.error = Some(READ_ONLY.into());
                }
            }
            Act::Form { kind, form } => {
                if self.allow_writes {
                    self.mode = Mode::Form { kind, form };
                } else {
                    self.error = Some(READ_ONLY.into());
                }
            }
            Act::Export(form) => {
                if self.export_cancel.is_some() {
                    self.note = Some("an export is running: Esc cancels it".into());
                } else {
                    self.mode = Mode::Export(form);
                }
            }
        }
    }

    fn copy(&mut self, text: &str, what: &str) {
        match self.clip.set(text) {
            Ok(()) => {
                self.error = None;
                self.note = Some(format!("copied {what}"))
            }
            Err(e) => self.error = Some(format!("clipboard: {e}")),
        }
    }

    fn switch(&mut self, v: ViewId) {
        self.view = v;
        self.note = None;
    }

    fn submit_form(&mut self, kind: FormKind, form: Form) {
        match &kind {
            FormKind::S3Put { bucket } => {
                let file = form.value(0).trim().to_string();
                let mut key = form.value(1).trim().to_string();
                if file.is_empty() {
                    self.error = Some("put: name a local file".into());
                    self.mode = Mode::Form { kind, form };
                    return;
                }
                if key.is_empty() || key.ends_with('/') {
                    let base = std::path::Path::new(&file)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    key.push_str(&base);
                }
                let path = match file.strip_prefix("~/") {
                    Some(rest) => std::env::var_os("HOME")
                        .map(|h| PathBuf::from(h).join(rest))
                        .unwrap_or_else(|| PathBuf::from(&file)),
                    None => PathBuf::from(&file),
                };
                self.mode = Mode::Confirm {
                    msg: format!("put {file} to s3://{bucket}/{key}?"),
                    job: Job::S3Put {
                        bucket: bucket.clone(),
                        key,
                        path,
                    },
                };
            }
            FormKind::DdbPut { table } => {
                let parsed: Result<Value, _> = serde_json::from_str(form.value(0).trim());
                match parsed {
                    Ok(item)
                        if item
                            .as_object()
                            .is_some_and(|o| !o.is_empty() && o.values().all(Value::is_object)) =>
                    {
                        let keys = self
                            .dynamo
                            .desc
                            .as_ref()
                            .map(|d| d.keys.clone())
                            .unwrap_or_default();
                        let key = dynamo::plain_item(&dynamo::key_of(&item, &keys));
                        self.mode = Mode::Confirm {
                            msg: format!("put item {key} into {table}?"),
                            job: Job::DdbPut {
                                table: table.clone(),
                                item,
                            },
                        };
                    }
                    Ok(_) => {
                        self.error = Some("put: an item is an object of attribute values, {\"pk\": {\"S\": \"a\"}}".into());
                        self.mode = Mode::Form { kind, form };
                    }
                    Err(e) => {
                        self.error = Some(format!("put: not JSON: {e}"));
                        self.mode = Mode::Form { kind, form };
                    }
                }
            }
        }
    }

    fn submit_export(&mut self, form: ExportForm) {
        let raw = form.path.trim().to_string();
        if raw.is_empty() {
            self.error = Some("export: a path, please".into());
            self.mode = Mode::Export(form);
            return;
        }
        let path = export::resolve(&raw, self.ctx.cwd());
        let cancel = Arc::new(AtomicBool::new(false));
        self.export_cancel = Some(cancel.clone());
        self.note = Some(format!("exporting to {}...", path.display()));
        self.run(Job::Export {
            view: self.view,
            spec: form.spec(),
            path,
            overwrite: false,
            cancel,
        });
    }

    fn handle_key(&mut self, key: KeyEvent) {
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => self.normal_key(key),
            Mode::Form { kind, mut form } => match form.handle_key(&key) {
                FormOutcome::Submit => self.submit_form(kind, form),
                FormOutcome::Cancel => self.note = Some("cancelled".into()),
                FormOutcome::Continue => self.mode = Mode::Form { kind, form },
            },
            Mode::Export(mut form) => match form.key(&key) {
                FormKey::Submit => self.submit_export(form),
                FormKey::Cancel => self.note = Some("cancelled".into()),
                FormKey::Continue => self.mode = Mode::Export(form),
            },
            Mode::Confirm { job, .. } => {
                if key.code == KeyCode::Char('y') {
                    if let Job::Export { cancel, .. } = &job {
                        self.export_cancel = Some(cancel.clone());
                    }
                    self.run(job);
                } else {
                    self.note = Some("cancelled".into());
                }
            }
        }
    }

    /// `Esc` with work running: cancel it. Returns whether it did.
    fn cancel_running(&mut self) -> bool {
        if let Some(c) = &self.export_cancel {
            c.store(true, Ordering::Relaxed);
            self.note = Some("cancelling the export...".into());
            return true;
        }
        if self.view == ViewId::Valkey && self.valkey.cancel_value_search() {
            self.note = Some("cancelling the value search...".into());
            return true;
        }
        let base = self.view_mut(self.view).base_mut();
        if base.load_all {
            base.load_all = false;
            self.note = Some("stopped loading pages".into());
            return true;
        }
        false
    }

    fn normal_key(&mut self, key: KeyEvent) {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        let v = self.view;
        let focus = self.view_ref(v).base().focus;
        // A prompt being typed owns every key.
        if let Some(p) = self.view_mut(v).base_mut().pane_mut(focus)
            && p.prompt.is_some()
        {
            self.prompt_key(key);
            return;
        }
        if focus == Focus::Detail
            && self
                .view_ref(v)
                .base()
                .detail
                .as_ref()
                .is_some_and(|d| d.typing())
        {
            self.detail_key(key);
            return;
        }
        if key.code == KeyCode::Esc && self.cancel_running() {
            return;
        }
        match key.code {
            KeyCode::Char(c @ '1'..='3') => {
                return self.switch(ViewId::ALL[(c as u8 - b'1') as usize]);
            }
            KeyCode::Char(']') => return self.move_focus(true),
            KeyCode::Char('[') => return self.move_focus(false),
            KeyCode::Char('s') => {
                let a = self.view_ref(v).export(focus);
                return self.act(a);
            }
            KeyCode::Char('R') => {
                if self.login_hold {
                    // After a failed login: try it again (`poll` starts
                    // it); a view that never listed lists once it is in.
                    self.login_hold = false;
                    self.login_error = None;
                    self.auth_note = None;
                    self.error = None;
                    if !self.view_ref(v).base().loaded {
                        return;
                    }
                }
                let a = self.view_mut(v).refresh(focus);
                return self.act(a);
            }
            KeyCode::Char('D') => {
                let a = self.view_ref(v).delete();
                return self.act(a);
            }
            KeyCode::Char('P') => {
                let a = self.view_ref(v).put();
                return self.act(a);
            }
            KeyCode::Char('?') if v == ViewId::Valkey => {
                let base = self.valkey.base_mut();
                base.focus = Focus::Middle;
                base.mid.prompt = Some((Prompt::Values, String::new()));
                return;
            }
            _ => {}
        }
        match focus {
            Focus::Detail => self.detail_key(key),
            f => self.list_key(f, key),
        }
    }

    /// `]` / `[`: the next / previous pane (the detail only once open).
    fn move_focus(&mut self, right: bool) {
        let base = self.view_mut(self.view).base_mut();
        let has_detail = base.detail.is_some();
        base.focus = match (base.focus, right) {
            (Focus::Left, true) => Focus::Middle,
            (Focus::Middle, true) if has_detail => Focus::Detail,
            (Focus::Middle, false) => Focus::Left,
            (Focus::Detail, false) => Focus::Middle,
            (f, _) => f,
        };
        if let Some(d) = base.detail.as_mut()
            && base.focus != Focus::Detail
        {
            d.view.full = false;
        }
    }

    fn list_key(&mut self, f: Focus, key: KeyEvent) {
        let v = self.view;
        let page = {
            let base = self.view_ref(v).base();
            base.pane(f).map_or(1, |p| p.height.max(1)) as isize
        };
        let mv = |s: &mut Self, d: isize| {
            if let Some(p) = s.view_mut(v).base_mut().pane_mut(f) {
                p.move_by(d);
            }
        };
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => mv(self, 1),
            KeyCode::Char('k') | KeyCode::Up => mv(self, -1),
            KeyCode::PageDown => mv(self, page),
            KeyCode::PageUp => mv(self, -page),
            KeyCode::Char('g') | KeyCode::Home => {
                if let Some(p) = self.view_mut(v).base_mut().pane_mut(f) {
                    p.home(false);
                }
            }
            KeyCode::Char('G') | KeyCode::End => {
                let base = self.view_mut(v).base_mut();
                if let Some(p) = base.pane_mut(f) {
                    p.home(true);
                }
                if f == Focus::Middle {
                    base.load_all = true;
                    base.load_until = base.mid.rows.len() + LOAD_ALL_MAX;
                    self.continue_load_all(v);
                }
            }
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                let a = match f {
                    Focus::Left => self.view_mut(v).open_left(),
                    _ => self.view_mut(v).open_mid(),
                };
                self.act(a);
            }
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => {
                if f == Focus::Middle {
                    match self.view_mut(v).up_mid() {
                        Some(a) => self.act(a),
                        None => self.view_mut(v).base_mut().focus = Focus::Left,
                    }
                }
            }
            KeyCode::Esc => {
                let a = self.view_mut(v).clear(f);
                self.act(a);
            }
            KeyCode::Char('/') => {
                if let Some(p) = self.view_mut(v).base_mut().pane_mut(f) {
                    let q = p.filter.clone();
                    p.prompt = Some((Prompt::Filter, q));
                }
            }
            KeyCode::Char('y') => match self.view_ref(v).copy_row(f) {
                Some(t) => self.copy(&t, &format!("{} bytes", t.len())),
                None => self.note = Some("nothing to copy".into()),
            },
            KeyCode::Char('m') if f == Focus::Middle => match self.view_ref(v).next_page() {
                Some(job) if !self.view_ref(v).base().paging => self.run(job),
                Some(_) => {}
                None => self.note = Some("that is everything".into()),
            },
            _ => {}
        }
        if f == Focus::Middle
            && matches!(
                key.code,
                KeyCode::Char('j') | KeyCode::Down | KeyCode::PageDown
            )
        {
            self.maybe_more();
        }
    }

    /// A key for the focused list's prompt (`/` live filter, `?` values).
    fn prompt_key(&mut self, key: KeyEvent) {
        let v = self.view;
        let f = self.view_ref(v).base().focus;
        let Some(p) = self.view_mut(v).base_mut().pane_mut(f) else {
            return;
        };
        let Some((kind, mut q)) = p.prompt.take() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                if kind == Prompt::Filter {
                    p.set_filter("");
                    let a = self.view_mut(v).filter_done(f);
                    self.act(a);
                }
            }
            KeyCode::Enter => match kind {
                Prompt::Filter => {
                    let a = self.view_mut(v).filter_done(f);
                    self.act(a);
                }
                Prompt::Values => {
                    let max = self.value_search_max;
                    let a = self.valkey.start_value_search(&q, max);
                    self.act(a);
                }
            },
            KeyCode::Backspace => {
                q.pop();
                if kind == Prompt::Filter {
                    p.set_filter(&q);
                }
                p.prompt = Some((kind, q));
            }
            KeyCode::Char(c) if !c.is_control() => {
                q.push(c);
                if kind == Prompt::Filter {
                    p.set_filter(&q);
                }
                p.prompt = Some((kind, q));
            }
            _ => p.prompt = Some((kind, q)),
        }
    }

    fn detail_key(&mut self, key: KeyEvent) {
        let v = self.view;
        let Some(d) = self.view_mut(v).base_mut().detail.as_mut() else {
            self.view_mut(v).base_mut().focus = Focus::Middle;
            return;
        };
        match d.key(key) {
            DetailAct::None => {}
            DetailAct::Back => {
                d.view.full = false;
                self.view_mut(v).base_mut().focus = Focus::Middle;
            }
            DetailAct::Copy(text, what) => self.copy(&text, &what),
            DetailAct::Note(n) => {
                self.error = None;
                self.note = Some(n)
            }
            DetailAct::Error(e) => self.error = Some(e),
            DetailAct::More(r) => {
                if self.view_ref(v).base().loading == 0 {
                    self.note = Some(format!("reading from {}...", jobs::size(r.read)));
                    self.run(Job::S3Range(r));
                }
            }
        }
    }

    // ------------------------------------------------------------ drawing

    fn cred_label(&self) -> String {
        if self.auth_note.is_some() {
            return "not configured".into();
        }
        if self.login_rx.is_some()
            && let Some(o) = self.source.as_ref().and_then(|s| s.origin())
        {
            return format!("logging in ({o})...");
        }
        if self.login_error.is_some() {
            return "login failed".into();
        }
        if let Some(i) = self.cred_info.or_else(|| self.creds.peek(&self.profile)) {
            return i.label(self.creds.now());
        }
        match &self.source {
            Some(s) => s.name().into(),
            None => "not configured".into(),
        }
    }

    fn status_line(&self) -> String {
        let region = self.env.as_ref().and_then(|e| e.region()).unwrap_or("-");
        let mut s = format!(
            " profile:{}  region:{region}  creds:{}",
            if self.profile.is_empty() {
                "-"
            } else {
                &self.profile
            },
            self.cred_label()
        );
        if let Some(e) = &self.error {
            s.push_str("  | ");
            s.push_str(e);
        } else if let Some(n) = &self.note {
            s.push_str("  | ");
            s.push_str(n);
        }
        s
    }

    /// Can `v` run with this profile (the cheap form of
    /// [`CloudTab::not_configured`], for `poll`)?
    fn configured(&self, v: ViewId) -> bool {
        let Some(env) = self.env.as_ref() else {
            return false;
        };
        let aws = env.region().is_some() && self.source.is_some() && self.auth_note.is_none();
        match v {
            ViewId::Valkey => match valkey::target_from_env(env) {
                Ok(t) => t.iam.is_none() || aws,
                Err(_) => false,
            },
            _ => aws,
        }
    }

    /// What to set, when `v` can't run with this profile.
    fn not_configured(&self, v: ViewId) -> Option<Vec<String>> {
        let env = self.env.as_ref()?;
        let p = &env.profile;
        let creds_lines = |what: &str, endpoint: &str| {
            let mut l = vec![
                format!("{what} needs AWS credentials from profile `{p}`."),
                "Set these in the profile's env section (Settings tab > Profiles,".into(),
                "or the HTTP tab's Profiles view; the http section is the fallback):".into(),
                String::new(),
                "  AWS_REGION              e.g. us-east-1".into(),
                "  and either static keys:".into(),
                "  AWS_ACCESS_KEY_ID".into(),
                "  AWS_SECRET_ACCESS_KEY".into(),
                "  AWS_SESSION_TOKEN       (optional)".into(),
                "  or a login command (prints credential-process JSON):".into(),
                "  CLOUD_LOGIN_CMD         e.g. my-login {user} {role} {account}".into(),
                "  CLOUD_USER CLOUD_PASSWORD CLOUD_ROLE CLOUD_ACCOUNT".into(),
                "                          (fill {user} {password} {role} {account})".into(),
                "  CLOUD_TOKEN_TTL_MIN     (optional: 55 when it prints no Expiration)".into(),
                endpoint.to_string(),
            ];
            let mut missing = Vec::new();
            if env.region().is_none() {
                missing.push("AWS_REGION");
            }
            if self.source.is_none() {
                missing.push("AWS_ACCESS_KEY_ID or CLOUD_LOGIN_CMD");
            }
            if !missing.is_empty() {
                l.push(String::new());
                l.push(format!("missing: {}", missing.join(", ")));
            }
            if let Some(n) = &self.auth_note {
                l.push(String::new());
                l.push(format!("credentials: {n}"));
            }
            (!missing.is_empty() || self.auth_note.is_some()).then_some(l)
        };
        match v {
            ViewId::Valkey => match valkey::target_from_env(env) {
                Err(e) => Some(vec![
                    format!("Valkey is not configured for profile `{p}`: {e}."),
                    "Set in the profile's env section:".into(),
                    String::new(),
                    "  VALKEY_URL=redis://[user:password@]host:6379[/db]".into(),
                    "             (rediss:// for TLS)".into(),
                    "  or, for ElastiCache IAM auth:".into(),
                    "  VALKEY_HOST, VALKEY_PORT (6379), VALKEY_USER".into(),
                    "  VALKEY_CACHE (default: the host's first label)".into(),
                    "  VALKEY_SERVERLESS=true   VALKEY_TLS=false   (optional)".into(),
                    "  + AWS credentials (below) to sign the auth token".into(),
                ]),
                Ok(t) if t.iam.is_some() => creds_lines(
                    "Valkey IAM auth",
                    "  (the token is signed for VALKEY_USER on VALKEY_CACHE)",
                ),
                Ok(_) => None,
            },
            ViewId::S3 => creds_lines(
                "S3",
                "  S3_ENDPOINT             (optional: MinIO / LocalStack)",
            ),
            ViewId::Dynamo => creds_lines(
                "DynamoDB",
                "  DYNAMODB_ENDPOINT       (optional: DynamoDB Local)",
            ),
        }
    }

    fn render_strip(&self, frame: &mut Frame, area: Rect) {
        let mut spans = vec![Span::raw(" ")];
        for v in ViewId::ALL {
            let label = format!(" {} {} ", v.index() + 1, v.label());
            let st = if v == self.view {
                Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            spans.push(Span::styled(label, st));
            spans.push(Span::raw(" "));
        }
        let right = if self.allow_writes {
            "writes on "
        } else {
            "read-only "
        };
        let used: usize = spans.iter().map(|s| s.content.len()).sum();
        let pad = (area.width as usize).saturating_sub(used + right.len());
        spans.push(Span::raw(" ".repeat(pad)));
        let st = if self.allow_writes {
            Style::default().fg(Color::LightRed)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        spans.push(Span::styled(right, st));
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_body(&mut self, frame: &mut Frame, area: Rect) {
        let v = self.view;
        if self.env.is_none() {
            let msg = format!("loading profile {}...", self.profile);
            frame.render_widget(
                Paragraph::new(msg).block(Block::default().borders(Borders::ALL)),
                area,
            );
            return;
        }
        if let Some(lines) = self.not_configured(v) {
            let w = area.width.saturating_sub(2) as usize;
            let text: Vec<Line> = lines.iter().map(|l| Line::raw(sanitize(l, 0, w))).collect();
            let block = Block::default()
                .borders(Borders::ALL)
                .title(format!(" {}: not configured ", v.label()))
                .border_style(Style::default().fg(Color::Yellow));
            frame.render_widget(
                Paragraph::new(text).block(block).wrap(Wrap { trim: false }),
                area,
            );
            return;
        }
        let loading = self.view_ref(v).base().loading > 0;
        let busy = if loading { "  ..." } else { "" };
        let left_title = format!("{}{busy}", self.view_ref(v).left_title());
        let mid_title = format!("{}{busy}", self.view_ref(v).mid_title());
        let mid_hint = self.view_ref(v).mid_hint();
        let base = self.view_mut(v).base_mut();
        let focus = base.focus;
        // `f`: the detail takes the whole body.
        if let Some(d) = base.detail.as_mut()
            && d.view.full
        {
            d.render(frame, area, focus == Focus::Detail);
            return;
        }
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(22),
                Constraint::Percentage(33),
                Constraint::Percentage(45),
            ])
            .split(area);
        base.left
            .render(frame, cols[0], &left_title, focus == Focus::Left);
        base.mid
            .render(frame, cols[1], &mid_title, focus == Focus::Middle);
        if base.mid.rows.is_empty() && base.mid.prompt.is_none() && cols[1].height > 2 {
            let r = Rect {
                x: cols[1].x + 1,
                y: cols[1].y + 1,
                width: cols[1].width.saturating_sub(2),
                height: 1,
            };
            let hint = if loading { "loading..." } else { mid_hint };
            frame.render_widget(
                Paragraph::new(Line::styled(
                    sanitize(hint, 0, r.width as usize),
                    Style::default().fg(Color::DarkGray),
                )),
                r,
            );
        }
        match base.detail.as_mut() {
            Some(d) => d.render(frame, cols[2], focus == Focus::Detail),
            None => {
                let hint = if base.mid.rows.is_empty() {
                    "Enter opens   / filters   R re-reads   F1 keys"
                } else {
                    "Enter opens   / filters   s exports   F1 keys"
                };
                frame.render_widget(
                    Paragraph::new(Line::styled(
                        sanitize(hint, 0, cols[2].width.saturating_sub(2) as usize),
                        Style::default().fg(Color::DarkGray),
                    ))
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(" detail ")
                            .border_style(Style::default().fg(Color::DarkGray)),
                    ),
                    cols[2],
                );
            }
        }
    }
}

impl Tab for CloudTab {
    fn name(&self) -> &str {
        "Cloud"
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        if area.height < 3 {
            return;
        }
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
            ])
            .split(area);
        self.render_strip(frame, rows[0]);
        self.render_body(frame, rows[1]);
        let status = self.status_line();
        let st = if self.error.is_some() {
            Style::default().fg(Color::LightRed)
        } else {
            Style::default().fg(Color::Gray)
        };
        frame.render_widget(
            Paragraph::new(Line::styled(
                sanitize(&status, 0, rows[2].width as usize),
                st,
            )),
            rows[2],
        );
        match &self.mode {
            Mode::Normal => {}
            Mode::Form { form, .. } => form.render(frame, rows[1]),
            Mode::Export(form) => form.render(frame, rows[1]),
            Mode::Confirm { msg, .. } => {
                profile_grid::render_confirm(frame, rows[1], &sanitize(msg, 0, 400))
            }
        }
    }

    fn handle_event(&mut self, event: &Event) {
        match event {
            Event::Key(k) if k.kind != KeyEventKind::Release => self.handle_key(*k),
            Event::Paste(text) => match &mut self.mode {
                Mode::Form { form, .. } => form.paste(text),
                Mode::Export(form) => form.paste(text),
                _ => {
                    let f = self.focus();
                    if let Some(p) = self.view_mut(self.view).base_mut().pane_mut(f)
                        && let Some((kind, q)) = p.prompt.as_mut()
                    {
                        q.push_str(text.lines().next().unwrap_or(""));
                        if *kind == Prompt::Filter {
                            let q = q.clone();
                            p.set_filter(&q);
                        }
                    }
                }
            },
            _ => {}
        }
    }

    fn poll(&mut self) -> bool {
        let mut changed = false;
        if !self.env_pinned && !self.profile.is_empty() {
            if self.store.is_some()
                && self.env_rx.is_none()
                && kludge_storage::env_generation() != self.env_gen
            {
                self.env_wanted = true;
            }
            if self.env_wanted && self.env_rx.is_none() {
                self.load_env();
                changed = true;
            }
            changed |= self.merge_env();
        }
        // The login: its answer, then a new one when nothing valid is
        // resident (first entry, a profile change, the refresh margin).
        changed |= self.merge_login();
        changed |= self.ensure_login();
        while let Ok(done) = self.rx.try_recv() {
            self.merge_done(done);
            changed = true;
        }
        for v in ViewId::ALL {
            if let Some(r) = self
                .view_mut(v)
                .base_mut()
                .detail
                .as_mut()
                .and_then(|d| d.poll())
            {
                match r {
                    Ok(n) => self.note = Some(n),
                    Err(e) => self.error = Some(e),
                }
                changed = true;
            }
        }
        // The view in front lists itself once per profile - after the
        // login, when it needs credentials from one (static keys need no
        // wait: the job's own `get` has them at once).
        let v = self.view;
        let waiting = self.view_needs_creds(v)
            && self.source.as_ref().is_some_and(|s| s.origin().is_some())
            && (self.login_rx.is_some() || self.login_hold);
        if self.configured(v) && !waiting {
            let view = self.view_mut(v);
            let base = view.base();
            if !base.loaded && base.loading == 0 {
                view.base_mut().loaded = true;
                let job = view.initial();
                self.run(job);
                changed = true;
            }
        }
        changed || self.in_flight() > 0 || self.env_rx.is_some() || self.login_rx.is_some()
    }

    fn config_changed(&mut self, config: &Arc<kludge_config::Config>) {
        self.allow_writes = config.cloud.allow_writes;
        self.value_search_max = config.cloud.value_search_max_keys.max(1);
    }

    fn profile_changed(&mut self, name: &str) {
        if name != self.profile {
            self.profile = name.to_string();
            self.env = None;
            self.env_wanted = true;
        }
    }

    fn captures_input(&self) -> bool {
        if !matches!(self.mode, Mode::Normal) {
            return true;
        }
        let base = self.view_ref(self.view).base();
        base.left.prompt.is_some()
            || base.mid.prompt.is_some()
            || base
                .detail
                .as_ref()
                .is_some_and(|d| d.typing() || (d.view.full && base.focus == Focus::Detail))
    }

    fn claims_digit_key(&self, c: char) -> bool {
        !self.captures_input() && matches!(c, '1'..='3')
    }

    fn claims_help_key(&self) -> bool {
        // `?` is the Valkey value search; F1 / `<leader> ?` still help.
        self.view == ViewId::Valkey
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "Cloud",
                bindings: vec![
                    (
                        "1 / 2 / 3",
                        "Valkey / S3 / DynamoDB view (<leader> N still jumps tabs)",
                    ),
                    ("] / [", "Next / previous pane: left, middle, detail"),
                    ("j/k  g/G  PgDn/PgUp", "Move in the list, or the detail"),
                    (
                        "Enter / l",
                        "Drill in: a namespace / bucket / table, a prefix, a key / object / item",
                    ),
                    (
                        "h / Backspace",
                        "Up a level (S3 prefix); at the top, back a pane",
                    ),
                    (
                        "/",
                        "Filter the list live (Enter keeps, Esc clears); Valkey: Enter also sets SCAN MATCH",
                    ),
                    (
                        "?",
                        "Valkey: search the listed keys' values (Esc cancels; F1 for help)",
                    ),
                    ("G", "Middle: the end, and keep loading pages (Esc stops)"),
                    (
                        "m",
                        "Middle: the next page (also loaded at the end of the list)",
                    ),
                    ("y", "Copy the row (list) or the line / V range (detail)"),
                    (
                        "s",
                        "Export what the pane shows (asks for a path and a format)",
                    ),
                    ("R", "Re-read the pane's level"),
                    (
                        "Esc",
                        "Cancel a running export / search / load; clear a filter",
                    ),
                    (
                        "D",
                        "Delete the object / item (needs [cloud] allow_writes; confirms)",
                    ),
                    (
                        "P",
                        "Put a local file / an item (needs [cloud] allow_writes; confirms)",
                    ),
                ],
            },
            HelpSection {
                title: "Cloud detail",
                bindings: vec![
                    ("z a/o/c/M/R", "Fold: toggle / open / close / all / none"),
                    ("/  n / N", "Search the value; next / previous hit"),
                    ("V  y / Y", "Select lines; copy them / the whole value"),
                    ("f", "Full size (f / q / Esc back)"),
                    (".", "JSON path filter (.a.b[0]; . alone clears)"),
                    ("r", "DynamoDB item: raw attribute-typed JSON / plain"),
                    ("m", "S3 object: read the next 1 MB"),
                    (
                        "h / l  z h / z l",
                        "Scroll sideways; h at the left edge goes back",
                    ),
                ],
            },
        ]
    }

    fn chat_context(&self) -> Option<ChatContext> {
        Some(ChatContext {
            kind: "cloud",
            summary: format!(
                "Cloud tab, profile {}: {}",
                self.profile,
                self.view_ref(self.view).summary()
            ),
            attachments: Vec::new(),
        })
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}

/// An in-memory clipboard for tests.
#[doc(hidden)]
pub struct MemClip(pub Arc<Mutex<String>>);

impl Clip for MemClip {
    fn get(&mut self) -> Result<String, String> {
        Ok(self.0.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }
    fn set(&mut self, text: &str) -> Result<(), String> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = text.to_string();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
