//! Cloud tab: browse Valkey, S3 and DynamoDB with the active profile's
//! credentials. Addon crate behind the `tab-cloud` feature on
//! `kludge-core` (default-on); `TabRole::Other`.
//!
//! ```text
//!  1 Valkey   2 S3   3 DynamoDB                               read-only
//! + s3://logs/2024/  3 -------------+ s3://logs/2024/01/app.log ---------+
//! | 01/                             | size: 18 B (18 bytes)              |
//! | 02/                             | type: text/plain                   |
//! | index.json               1.2 KB | ...                                |
//! +---------------------------------+------------------------------------+
//!  profile:dev  region:us-east-1  creds:static  | last error
//! ```
//!
//! The shape: a view strip (`1` / `2` / `3`, `]` / `[`), a list and a
//! detail per view (`views/`), a status row. Keys are handled on the
//! session thread and never block: a [`jobs::Job`] runs on the shared
//! runtime (credentials fetched through the session's
//! [`auth::CredCache`] first), and its result comes back through a
//! channel drained in [`Tab::poll`]. `render` only draws.

pub mod auth;
pub mod aws;
pub mod check;
pub mod dynamo;
pub mod jobs;
pub mod mock;
pub mod s3;
pub mod valkey;
pub mod views;
pub mod window;

use std::path::PathBuf;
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

use crate::auth::{AuthError, CloudEnv, CredCache, CredInfo, CredentialSource, source_in};
use crate::aws::Access;
use crate::dynamo::TableStore;
use crate::jobs::{Job, Outcome, ViewId};
use crate::s3::ObjectStore;
use crate::valkey::KvBrowser;
use crate::views::dynamo::DynamoView;
use crate::views::s3::S3View;
use crate::views::valkey::ValkeyView;
use crate::views::{Act, Focus, FormKind, View};
use crate::window::sanitize;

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
                result: Err("the request failed (worker stopped)".into()),
                auth: None,
                cred: None,
            });
        }
    }
}

/// A profile load: the name asked for and what the store said.
type EnvLoad = (String, Result<Option<EnvProfile>, String>);

/// The popup the tab has up, if any.
enum Mode {
    Normal,
    Filter(Form),
    Form { kind: FormKind, form: Form },
    Confirm { msg: String, job: Job },
}

/// What the refused-write message says.
pub const READ_ONLY: &str = "read-only: set [cloud] allow_writes = true to write";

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
    allow_writes: bool,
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
        Self::with_parts(
            Some(EnvStore::new(kv)),
            rt,
            ctx,
            Backends::real(),
            Box::new(SystemClip),
        )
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
            allow_writes: false,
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

    /// Rows the active list built on the last frame (the windowing
    /// check) and how many it holds.
    pub fn list_rows(&self) -> (usize, usize) {
        let p = &self.view_ref(self.view).base().pane;
        (p.built, p.rows.len())
    }

    /// Fill the Valkey list directly (the windowing measurement).
    #[doc(hidden)]
    pub fn fill_valkey_for_tests(&mut self, keys: Vec<String>) {
        views::listed(&mut self.valkey.base, keys);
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
        self.env = Some(env);
        if !same {
            self.env_epoch += 1;
            self.valkey = ValkeyView::default();
            self.s3 = S3View::default();
            self.dynamo = DynamoView::default();
            self.auth_note = None;
            self.cred_info = None;
            self.error = None;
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
        self.view_mut(view).base_mut().loading += 1;
        let epoch = self.env_epoch;
        let reply = Reply {
            tx: self.tx.clone(),
            view,
            epoch,
            sent: false,
        };
        let backends = self.backends.clone();
        let cache = self.creds.clone();
        let cwd = self.ctx.cwd_buf();
        self.rt.spawn(async move {
            let mut done = Done {
                view,
                epoch,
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
            done.result = jobs::execute(job, &backends, &access, &cwd).await;
            reply.send(done);
        });
    }

    fn merge_done(&mut self, d: Done) {
        if d.epoch != self.env_epoch {
            // Started under another profile (the views were reset).
            return;
        }
        let base = self.view_mut(d.view).base_mut();
        base.loading = base.loading.saturating_sub(1);
        if let Some(info) = d.cred {
            self.cred_info = Some(info);
            self.auth_note = None;
        }
        match d.result {
            Ok(Outcome::Written(msg)) => {
                self.error = None;
                self.note = Some(msg);
                let act = self.view_mut(d.view).refresh();
                self.act(act);
            }
            Ok(o) => {
                self.error = None;
                self.view_mut(d.view).merge(o);
            }
            Err(e) => {
                if let Some(AuthError::NotConfigured(m)) = &d.auth {
                    self.auth_note = Some(m.clone());
                }
                let base = self.view_mut(d.view).base_mut();
                if let Some(det) = base.detail.as_mut()
                    && det.doc.text() == "loading..."
                {
                    *det = window::Detail::new(det.title.clone(), format!("error: {e}"));
                }
                self.error = Some(e);
            }
        }
    }

    // ------------------------------------------------------------ keys

    fn act(&mut self, a: Act) {
        match a {
            Act::None => {}
            Act::Run(job) => self.run(job),
            Act::Copy(text) => self.copy(&text),
            Act::Note(n) => self.note = Some(n),
            Act::Confirm { msg, job } => {
                if self.allow_writes {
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
        }
    }

    fn copy(&mut self, text: &str) {
        match self.clip.set(text) {
            Ok(()) => self.note = Some(format!("copied {} bytes", text.len())),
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

    fn handle_key(&mut self, key: KeyEvent) {
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => self.normal_key(key),
            Mode::Filter(mut form) => match form.handle_key(&key) {
                FormOutcome::Submit => {
                    let f = form.value(0).to_string();
                    let a = self.view_mut(self.view).apply_filter(&f);
                    self.act(a);
                }
                FormOutcome::Cancel => {}
                FormOutcome::Continue => self.mode = Mode::Filter(form),
            },
            Mode::Form { kind, mut form } => match form.handle_key(&key) {
                FormOutcome::Submit => self.submit_form(kind, form),
                FormOutcome::Cancel => self.note = Some("cancelled".into()),
                FormOutcome::Continue => self.mode = Mode::Form { kind, form },
            },
            Mode::Confirm { job, .. } => {
                if key.code == KeyCode::Char('y') {
                    self.run(job);
                } else {
                    self.note = Some("cancelled".into());
                }
            }
        }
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
        let page = |s: &Self| {
            let b = s.view_ref(v).base();
            match focus {
                Focus::List => b.pane.height.max(1) as isize,
                Focus::Detail => b.detail.as_ref().map_or(1, |d| d.height.max(1)) as isize,
            }
        };
        let mv = |s: &mut Self, d: isize| {
            let b = s.view_mut(v).base_mut();
            match (focus, b.detail.as_mut()) {
                (Focus::Detail, Some(det)) => det.scroll(d),
                _ => b.pane.move_by(d),
            }
        };
        match key.code {
            KeyCode::Char(c @ '1'..='3') => self.switch(ViewId::ALL[(c as u8 - b'1') as usize]),
            KeyCode::Char(']') => self.switch(ViewId::ALL[(v.index() + 1) % 3]),
            KeyCode::Char('[') => self.switch(ViewId::ALL[(v.index() + 2) % 3]),
            KeyCode::Char('j') | KeyCode::Down => mv(self, 1),
            KeyCode::Char('k') | KeyCode::Up => mv(self, -1),
            KeyCode::PageDown => {
                let p = page(self);
                mv(self, p);
            }
            KeyCode::PageUp => {
                let p = page(self);
                mv(self, -p);
            }
            KeyCode::Char('g') | KeyCode::Home => {
                let b = self.view_mut(v).base_mut();
                match (focus, b.detail.as_mut()) {
                    (Focus::Detail, Some(d)) => d.top = 0,
                    _ => b.pane.home(false),
                }
            }
            KeyCode::Char('G') | KeyCode::End => {
                let b = self.view_mut(v).base_mut();
                match (focus, b.detail.as_mut()) {
                    (Focus::Detail, Some(d)) => d.top = d.doc.lines().saturating_sub(d.height),
                    _ => b.pane.home(true),
                }
            }
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                if focus == Focus::List {
                    let a = self.view_mut(v).open();
                    self.act(a);
                }
            }
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => {
                if focus == Focus::Detail {
                    self.view_mut(v).base_mut().focus = Focus::List;
                } else {
                    let a = self.view_mut(v).back();
                    self.act(a);
                }
            }
            KeyCode::Esc => {
                if focus == Focus::Detail {
                    self.view_mut(v).base_mut().focus = Focus::List;
                } else if !self.view_ref(v).filter_value().is_empty() {
                    let a = self.view_mut(v).apply_filter("");
                    self.act(a);
                }
            }
            KeyCode::Char('/') => {
                let title = match v {
                    ViewId::Valkey => "SCAN MATCH pattern (a word matches *word*)",
                    _ => "filter the list",
                };
                let value = self.view_ref(v).filter_value();
                self.mode = Mode::Filter(Form::new(title, "apply").field("filter", &value));
            }
            KeyCode::Char('y') => {
                let text = match focus {
                    Focus::Detail => self
                        .view_ref(v)
                        .base()
                        .detail
                        .as_ref()
                        .map(|d| d.doc.text().to_string()),
                    Focus::List => self.view_ref(v).copy_row(),
                };
                match text {
                    Some(t) => self.copy(&t),
                    None => self.note = Some("nothing to copy".into()),
                }
            }
            KeyCode::Char('R') => {
                let a = self.view_mut(v).refresh();
                self.act(a);
            }
            KeyCode::Char('m') => {
                let a = self.view_mut(v).more();
                self.act(a);
            }
            KeyCode::Char('D') => {
                let a = self.view_ref(v).delete();
                self.act(a);
            }
            KeyCode::Char('P') => {
                let a = self.view_ref(v).put();
                self.act(a);
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ drawing

    fn cred_label(&self) -> String {
        if self.auth_note.is_some() {
            return "not configured".into();
        }
        if let Some(i) = self.cred_info.or_else(|| self.creds.peek(&self.profile)) {
            return i.label(SystemTime::now());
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
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
            .split(area);
        let loading = self.view_ref(v).base().loading > 0;
        let title = format!(
            "{}{}",
            self.view_ref(v).list_title(),
            if loading { "  ..." } else { "" }
        );
        let view = self.view_mut(v);
        let focus = view.base().focus;
        let base = view.base_mut();
        base.pane
            .render(frame, cols[0], &title, focus == Focus::List);
        match base.detail.as_mut() {
            Some(d) => d.render(frame, cols[1], focus == Focus::Detail),
            None => {
                let hint = if loading {
                    "loading..."
                } else if base.pane.rows.is_empty() {
                    "(empty)  R re-reads"
                } else {
                    "Enter opens   / filters   R re-reads   ? keys"
                };
                frame.render_widget(
                    Paragraph::new(Line::styled(hint, Style::default().fg(Color::DarkGray))).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(" detail ")
                            .border_style(Style::default().fg(Color::DarkGray)),
                    ),
                    cols[1],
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
            Mode::Filter(form) | Mode::Form { form, .. } => form.render(frame, rows[1]),
            Mode::Confirm { msg, .. } => {
                profile_grid::render_confirm(frame, rows[1], &sanitize(msg, 0, 400))
            }
        }
    }

    fn handle_event(&mut self, event: &Event) {
        match event {
            Event::Key(k) if k.kind != KeyEventKind::Release => self.handle_key(*k),
            Event::Paste(text) => {
                if let Mode::Filter(form) | Mode::Form { form, .. } = &mut self.mode {
                    form.paste(text);
                }
            }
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
        while let Ok(done) = self.rx.try_recv() {
            self.merge_done(done);
            changed = true;
        }
        // The view in front lists itself once per profile.
        let v = self.view;
        if self.configured(v) {
            let view = self.view_mut(v);
            let base = view.base();
            if !base.loaded && base.loading == 0 {
                view.base_mut().loaded = true;
                let job = view.initial();
                self.run(job);
                changed = true;
            }
        }
        changed || self.in_flight() > 0 || self.env_rx.is_some()
    }

    fn config_changed(&mut self, config: &Arc<kludge_config::Config>) {
        self.allow_writes = config.cloud.allow_writes;
    }

    fn profile_changed(&mut self, name: &str) {
        if name != self.profile {
            self.profile = name.to_string();
            self.env = None;
            self.env_wanted = true;
        }
    }

    fn captures_input(&self) -> bool {
        !matches!(self.mode, Mode::Normal)
    }

    fn claims_digit_key(&self, c: char) -> bool {
        matches!(self.mode, Mode::Normal) && matches!(c, '1'..='3')
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![HelpSection {
            title: "Cloud",
            bindings: vec![
                (
                    "1 / 2 / 3",
                    "Valkey / S3 / DynamoDB view (<leader> N still jumps tabs)",
                ),
                ("] / [", "Next / previous view"),
                (
                    "j/k  g/G  PgDn/PgUp",
                    "Move in the list, or scroll the detail",
                ),
                (
                    "Enter / l",
                    "Open: a key, a bucket / prefix / object, a table / item",
                ),
                ("h / Esc", "Back to the list; in the list, up a level"),
                ("/", "Filter (Valkey: the SCAN MATCH pattern)"),
                ("y", "Copy the row (list) or the whole value (detail)"),
                ("R", "Re-read the current level"),
                ("m", "More: the next SCAN / S3 / DynamoDB page"),
                (
                    "D",
                    "Delete the object / item (needs [cloud] allow_writes; confirms)",
                ),
                (
                    "P",
                    "Put a local file / an item (needs [cloud] allow_writes; confirms)",
                ),
            ],
        }]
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
