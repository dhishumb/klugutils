//! Cloud tab: browse Valkey, S3 and DynamoDB with the active profile's
//! credentials. Addon crate behind the `tab-cloud` feature on
//! `kludge-core` (default-on); `TabRole::Other`.
//!
//! ```text
//!  1 Valkey   2 S3   3 DynamoDB                                  read-only
//! + buckets  2 ---+ s3://logs/2024/  3 ----+ s3://logs/config.json  L1/4 -+
//! | assets        | 01/                    | 41 B  application/json  ...  |
//! | logs          | 02/                    | {                            |
//! |               | index.json      1.2 KB |   "level": "info",           |
//! +---------------+------------------------+------------------------------+
//!  profile:dev  region:us-east-1  creds:static  | last note or error
//! ```
//!
//! The shape: a view strip (`1` .. `3`; Adapt, opened by `A`, joins it
//! while it is open), three panes per view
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

pub mod adapt;
pub mod auth;
pub mod aws;
pub mod check;
pub mod connections;
pub mod detail;
pub mod dynamo;
pub mod export;
pub mod filter_expr;
pub mod jobs;
pub mod mock;
pub mod s3;
pub mod scoped;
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
    ChatContext, Clip, Form, FormOutcome, HelpSection, SessionCtx, Tab, TabAction, profile_grid,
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
use crate::connections::{ConnAuth, ConnStore, PROFILE_CONN, ValkeyConn};
use crate::detail::DetailAct;
use crate::dynamo::TableStore;
use crate::export::{ExportForm, FormKey};
use crate::jobs::{AdaptTag, Job, Outcome, ViewId};
use crate::s3::ObjectStore;
use crate::valkey::KvBrowser;
use crate::views::adapt::{AdaptView, Pick};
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
    /// The `valkey_epoch` it started in: a Valkey result from before a
    /// connection switch is dropped.
    conn_epoch: u64,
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
    conn_epoch: u64,
    page: bool,
    export: bool,
    /// An Adapt job's tag: a dropped worker still answers its section.
    adapt: Option<AdaptTag>,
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
                conn_epoch: self.conn_epoch,
                partial: false,
                page: self.page,
                export: self.export,
                result: match self.adapt.take() {
                    Some(tag) => Ok(Outcome::Adapt {
                        tag,
                        result: Err("the request failed (worker stopped)".into()),
                    }),
                    None => Err("the request failed (worker stopped)".into()),
                },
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
    /// `n` / `e` in the Valkey connections: add (`old: None`) or edit one.
    ConnForm {
        old: Option<String>,
        form: Form,
    },
    /// `d` on a stored Valkey connection: `y` removes it.
    ConnDelete {
        name: String,
    },
}

/// A connection-store answer: the list, or a write's note / error.
enum ConnDone {
    Listed(Result<Vec<ValkeyConn>, String>),
    Wrote(Result<String, String>),
}

/// What the refused-write message says.
pub const READ_ONLY: &str = "read-only: set [cloud] allow_writes = true to write";

/// `G` stops loading pages after this many more rows (`G` again goes on).
pub const LOAD_ALL_MAX: usize = 100_000;

/// Tab 8: Valkey / S3 / DynamoDB / Adapt.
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
    /// The view Adapt was opened from (`Esc` / `[` there go back to it;
    /// `A` in Valkey is the only way in today).
    adapt_from: ViewId,
    valkey: ValkeyView,
    s3: S3View,
    dynamo: DynamoView,
    adapt: AdaptView,
    tx: mpsc::Sender<Done>,
    rx: mpsc::Receiver<Done>,
    error: Option<String>,
    note: Option<String>,
    /// Why credentials can't be had (`NotConfigured` from the source).
    auth_note: Option<String>,
    cred_info: Option<CredInfo>,
    mode: Mode,
    clip: Box<dyn Clip>,
    /// The Valkey connections (`cloud/valkey`); `None` in tests that
    /// don't give one.
    conn_store: Option<ConnStore>,
    conns: Vec<ValkeyConn>,
    conn_rx: Option<mpsc::Receiver<ConnDone>>,
    /// `connections::generation()` when `conns` was read (`u64::MAX`:
    /// never).
    conns_gen: u64,
    /// `R` on the connections: read them again.
    conns_wanted: bool,
    /// The connection this session picked (`Enter`); `None` = the
    /// profile's own, when it has one.
    valkey_conn: Option<String>,
    /// Bumped on every connect: older Valkey results are dropped.
    valkey_epoch: u64,
    /// A `TabAction` for the shell (`e`: open the profile in Settings).
    pending: Option<TabAction>,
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
        t.creds = Arc::new(CredCache::new().with_store(CredStore::new(kv.clone())));
        t.conn_store = Some(ConnStore::new(kv));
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
            adapt_from: ViewId::Valkey,
            valkey: ValkeyView::default(),
            s3: S3View::default(),
            dynamo: DynamoView::default(),
            adapt: AdaptView::default(),
            tx,
            rx,
            error: None,
            note: None,
            auth_note: None,
            cred_info: None,
            mode: Mode::Normal,
            clip,
            conn_store: None,
            conns: Vec::new(),
            conn_rx: None,
            conns_gen: u64::MAX,
            conns_wanted: false,
            valkey_conn: None,
            valkey_epoch: 0,
            pending: None,
        }
    }

    /// Tests: keep the Valkey connections in `store`.
    #[doc(hidden)]
    pub fn set_conn_store(&mut self, store: ConnStore) {
        self.conn_store = Some(store);
        self.conns_gen = u64::MAX;
    }

    /// The Valkey connections read so far (tests).
    pub fn valkey_connections(&self) -> &[ValkeyConn] {
        &self.conns
    }

    /// The Valkey connection this session uses: its name and the env it
    /// connects with, or why not; `None` when nothing is picked.
    fn valkey_target(&self) -> Option<(String, Result<CloudEnv, String>)> {
        let env = self.env.as_ref()?;
        match &self.valkey_conn {
            Some(n) => connections::resolve(env, &self.conns, n).map(|r| (n.clone(), r)),
            // The profile's own (also when there is no list at all, so the
            // "not configured" screen says what to set).
            None if connections::profile_names_one(env) || self.conns.is_empty() => {
                Some((PROFILE_CONN.to_string(), Ok(env.clone())))
            }
            None => None,
        }
    }

    /// [`Self::valkey_target`]'s env, when it resolves.
    fn valkey_env(&self) -> Option<CloudEnv> {
        self.valkey_target().and_then(|(_, r)| r.ok())
    }

    /// Hand the view its connection rows (after a list read, a profile
    /// load, a connect).
    fn sync_valkey_rows(&mut self) {
        let Some(env) = self.env.as_ref() else { return };
        let entries = connections::entries(env, &self.conns);
        let connected = self.valkey_target().map(|(n, _)| n);
        self.valkey.set_conns(entries, connected);
    }

    /// Read the connections on a std thread (the store `block_on`s).
    fn load_conns(&mut self) {
        let Some(store) = self.conn_store.clone() else {
            return;
        };
        self.conns_wanted = false;
        self.conns_gen = connections::generation();
        let (tx, rx) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("kludge-cloud-valkey".into())
            .spawn(move || {
                let _ = tx.send(ConnDone::Listed(store.list()));
            });
        if started.is_ok() {
            self.conn_rx = Some(rx);
        }
    }

    /// Write to the connection store on a std thread; `what` is the note.
    fn write_conn(
        &mut self,
        what: String,
        op: impl FnOnce(&ConnStore) -> Result<(), String> + Send + 'static,
    ) {
        let Some(store) = self.conn_store.clone() else {
            self.error = Some("valkey connections: no store".into());
            return;
        };
        let (tx, rx) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("kludge-cloud-valkey".into())
            .spawn(move || {
                let _ = tx.send(ConnDone::Wrote(op(&store).map(|()| what)));
            });
        match started {
            Ok(_) => self.conn_rx = Some(rx),
            Err(e) => self.error = Some(format!("valkey connections: {e}")),
        }
    }

    fn merge_conns(&mut self) -> bool {
        let Some(rx) = &self.conn_rx else {
            return false;
        };
        let done = match rx.try_recv() {
            Ok(d) => d,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.conn_rx = None;
                return true;
            }
        };
        self.conn_rx = None;
        match done {
            ConnDone::Listed(Ok(list)) => {
                self.conns = list;
                // The picked one went away: back to the profile's own.
                if let Some(n) = &self.valkey_conn
                    && n != PROFILE_CONN
                    && !self.conns.iter().any(|c| c.name == *n)
                {
                    self.valkey_conn = None;
                    self.reset_valkey();
                }
                self.sync_valkey_rows();
            }
            ConnDone::Listed(Err(e)) => self.error = Some(format!("valkey connections: {e}")),
            ConnDone::Wrote(Ok(note)) => {
                self.error = None;
                self.note = Some(note);
                // Re-read (the generation moved).
                self.conns_wanted = true;
            }
            ConnDone::Wrote(Err(e)) => self.error = Some(format!("valkey connections: {e}")),
        }
        true
    }

    /// Start the Valkey view over (a new connection): its in-flight
    /// results are dropped, `poll` lists it again.
    fn reset_valkey(&mut self) {
        self.valkey_epoch += 1;
        self.valkey = ValkeyView::default();
        self.sync_valkey_rows();
    }

    /// `Enter` on a connection: use it in this session.
    fn connect(&mut self, name: String) {
        self.valkey_conn = Some(name.clone());
        self.reset_valkey();
        self.valkey.base_mut().focus = views::Focus::Middle;
        match self.valkey_target() {
            Some((_, Err(e))) => self.error = Some(e),
            _ => {
                self.error = None;
                self.note = Some(format!("valkey: {name}"));
            }
        }
    }

    /// `n` (add, into `section` when the cursor is in one; else
    /// `manual`) / `e` (edit `old`, its password shown as
    /// [`connections::PASSWORD_KEPT`]) a Valkey connection: the fields
    /// in [`conn_field`] order.
    fn conn_form(&mut self, old: Option<&ValkeyConn>, section: Option<ConnAuth>) {
        let fresh;
        let (title, c) = match old {
            Some(c) => (format!("edit Valkey connection {}", c.name), c),
            None => {
                let mut n = ValkeyConn::new("", section.unwrap_or(ConnAuth::Manual), "");
                // A profile that says `VALKEY_SERVERLESS=true` prefills it.
                n.serverless = self
                    .env
                    .as_ref()
                    .and_then(|e| e.flag("VALKEY_SERVERLESS"))
                    .unwrap_or(false);
                fresh = n;
                ("add a Valkey connection".to_string(), &fresh)
            }
        };
        let password = match &c.password {
            Some(_) => connections::PASSWORD_KEPT,
            None => "",
        };
        let sections: Vec<&str> = ConnAuth::SECTIONS.iter().map(|a| a.section()).collect();
        let mut form = Form::new(title, "save")
            .field("alias", &c.name)
            .choice("section", &sections, c.auth.section())
            .field("host", &c.host)
            .field("port", &c.port.to_string())
            .field("user", c.user.as_deref().unwrap_or(""))
            .masked_field("password", password)
            .field("timeout ms", &c.timeout_ms.to_string())
            .toggle("TLS", c.tls)
            .toggle("IAM auth", c.iam)
            .field("cache name", c.cache.as_deref().unwrap_or(""))
            .toggle("serverless", c.serverless);
        sync_conn_form(&mut form);
        self.mode = Mode::ConnForm {
            old: old.map(|c| c.name.clone()),
            form,
        };
    }

    /// The connection the form describes, or why not (said in the
    /// form's status line).
    fn conn_from_form(&self, old: Option<&str>, form: &Form) -> Result<ValkeyConn, String> {
        use conn_field::*;
        let auth = ConnAuth::parse(form.value(SECTION)).unwrap_or(ConnAuth::Manual);
        let stored = old.and_then(|o| self.conns.iter().find(|c| c.name == o));
        let mut c = ValkeyConn::new(form.value(ALIAS), auth, form.value(HOST));
        let port = form.value(PORT).trim();
        if !port.is_empty() {
            c.port = port
                .parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
                .ok_or_else(|| format!("port: 1..65535, not `{port}`"))?;
        }
        let timeout = form.value(TIMEOUT).trim();
        if !timeout.is_empty() {
            c.timeout_ms = timeout.parse::<u32>().map_err(|_| {
                format!(
                    "timeout: {}..{} ms, not `{timeout}`",
                    connections::TIMEOUT_RANGE.start(),
                    connections::TIMEOUT_RANGE.end()
                )
            })?;
        }
        c.user = Some(form.value(USER).to_string());
        let typed = form.value(PASSWORD);
        c.password = match stored {
            Some(s) if typed == connections::PASSWORD_KEPT => s.password.clone(),
            _ => Some(typed.to_string()),
        };
        c.tls = form.is_on(TLS);
        c.iam = auth == ConnAuth::Aws && form.is_on(IAM);
        if c.iam && form.value(USER).trim().is_empty() {
            return Err("user: IAM auth signs the token for a user - type it".into());
        }
        // aws + IAM: the cache the token is signed for (empty = the
        // host's first label).
        c.cache = c.iam.then(|| form.value(CACHE).to_string());
        // aws + IAM: a serverless cache (the token's ResourceType).
        c.serverless = c.iam && form.is_on(SERVERLESS);
        // Not in the form: a v1 URL's `/db` (or the CLI's `--db`) stays.
        c.db = stored.and_then(|s| s.db);
        let c = c.checked()?;
        let taken = self
            .conns
            .iter()
            .any(|o| o.name == c.name && old != Some(c.name.as_str()));
        if taken {
            return Err(format!("a connection `{}` exists: e edits it", c.name));
        }
        Ok(c)
    }

    fn submit_conn(&mut self, old: Option<String>, mut form: Form) {
        let c = match self.conn_from_form(old.as_deref(), &form) {
            Ok(c) => c,
            Err(e) => {
                form.set_status(e);
                self.mode = Mode::ConnForm { old, form };
                return;
            }
        };
        // Editing the one in use: reconnect with the new settings.
        if old.is_some() && old == self.valkey_conn {
            self.valkey_conn = Some(c.name.clone());
            self.reset_valkey();
        }
        let note = format!("saved Valkey connection {} [{}]", c.name, c.auth.section());
        let old_name = old.unwrap_or_else(|| c.name.clone());
        self.write_conn(note, move |s| s.replace(&old_name, &c));
    }

    /// `e` where the profile is what's missing: open it in Settings.
    fn edit_profile_in_settings(&mut self) {
        let p = self
            .env
            .as_ref()
            .map(|e| e.profile.clone())
            .unwrap_or_else(|| self.profile.clone());
        self.pending = Some(TabAction::OpenTabAt {
            name: "settings".into(),
            target: format!("profile:{p}"),
        });
    }

    /// `n` / `e` / `d` on the Valkey connections (left pane). Returns
    /// whether the key was one of them.
    fn conn_key(&mut self, key: &KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('n') => {
                let section = self.valkey.selected_section();
                self.conn_form(None, section);
                true
            }
            KeyCode::Char('e') => {
                match self.valkey.selected_conn().cloned() {
                    Some(c) if c.implicit => self.edit_profile_in_settings(),
                    Some(c) => {
                        if let Some(stored) = self.conns.iter().find(|s| s.name == c.name).cloned()
                        {
                            self.conn_form(Some(&stored), None);
                        }
                    }
                    None => self.note = Some("e edits a connection: move to one".into()),
                }
                true
            }
            KeyCode::Char('d') => {
                match self.valkey.selected_conn().cloned() {
                    Some(c) if c.implicit => {
                        self.note = Some(
                            "the profile's own connection: e edits the profile's VALKEY_* keys"
                                .into(),
                        )
                    }
                    Some(c) => self.mode = Mode::ConnDelete { name: c.name },
                    None => self.note = Some("d removes a connection: move to one".into()),
                }
                true
            }
            _ => false,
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
            ViewId::Adapt => &self.adapt,
        }
    }

    fn view_mut(&mut self, v: ViewId) -> &mut dyn View {
        match v {
            ViewId::Valkey => &mut self.valkey,
            ViewId::S3 => &mut self.s3,
            ViewId::Dynamo => &mut self.dynamo,
            ViewId::Adapt => &mut self.adapt,
        }
    }

    /// The Adapt view (tests and the glyph guard read its state).
    pub fn adapt_view(&self) -> &AdaptView {
        &self.adapt
    }

    /// The Adapt settings of the profile, or what is missing.
    fn adapt_config(&self) -> Option<Result<adapt::AdaptConfig, Vec<String>>> {
        self.env.as_ref().map(adapt::AdaptConfig::from_env)
    }

    /// The Valkey connection Adapt reads hashes with: `ADAPT_VALKEY`'s,
    /// else the Valkey view's. Its name and env, or why not.
    fn adapt_valkey_target(&self) -> Result<(String, CloudEnv), String> {
        let env = self.env.as_ref().ok_or("loading the profile...")?;
        match self.adapt.cfg.as_ref().and_then(|c| c.valkey.clone()) {
            Some(alias) => match connections::resolve(env, &self.conns, &alias) {
                Some(Ok(e)) => Ok((alias, e)),
                Some(Err(e)) => Err(format!("{}: {e}", adapt::KEY_VALKEY)),
                None => Err(format!(
                    "{} names `{alias}`, which is no Valkey connection",
                    adapt::KEY_VALKEY
                )),
            },
            None => match self.valkey_target() {
                Some((n, Ok(e))) => Ok((n, e)),
                Some((_, Err(e))) => Err(e),
                None => Err(format!(
                    "no Valkey connection: set {} or connect one in the Valkey view",
                    adapt::KEY_VALKEY
                )),
            },
        }
    }

    /// `A` in the Valkey keys: the Adapt view (reached only this way).
    /// A key under `ADAPT_LIVE_PREFIX` opens that provider; any other
    /// key (or none) opens on the provider list.
    fn open_in_adapt(&mut self) {
        let v = self.view;
        if v != ViewId::Valkey {
            return;
        }
        let cfg = match self.adapt_config() {
            Some(Ok(c)) => c,
            _ => {
                self.enter_adapt(v);
                self.note =
                    Some("A: the Adapt view is not configured (its keys are listed)".into());
                return;
            }
        };
        let key = self.valkey.copy_row(Focus::Middle);
        let name = key
            .as_deref()
            .and_then(|k| k.strip_prefix(cfg.live_prefix.as_str()))
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        self.enter_adapt(v);
        match name {
            Some(name) => {
                let a = self.adapt.pick(Pick::Name(name));
                self.act(a);
            }
            None => {
                self.adapt.base.focus = Focus::Left;
                if let Some(k) = key {
                    self.note = Some(format!(
                        "Adapt: {k} is not under {} ({}): the provider list",
                        adapt::KEY_LIVE_PREFIX,
                        cfg.live_prefix
                    ));
                }
            }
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
            // (The Adapt keys are in `PROFILE_KEYS`: a change lands here.)
            self.env_epoch += 1;
            self.valkey = ValkeyView::default();
            self.s3 = S3View::default();
            self.dynamo = DynamoView::default();
            self.adapt = AdaptView::default();
            self.auth_note = None;
            self.cred_info = None;
            self.error = None;
            self.login_rx = None;
            self.login_error = None;
            self.login_hold = false;
            self.auto_after = None;
            let cfg = self.adapt_config().and_then(Result::ok);
            self.adapt.set_config(cfg);
        }
        self.sync_valkey_rows();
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
            && *generation == self.creds.generation()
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
                    (self.print.clone(), self.creds.generation(), at)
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
                .valkey_env()
                .and_then(|e| valkey::target_from_env(&e).ok())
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
        let adapt_tag = match &job {
            Job::Adapt { tag, .. } => Some(tag.clone()),
            _ => None,
        };
        // Valkey runs against the picked connection: its env is the
        // profile with the connection's `VALKEY_*` keys (credentials are
        // still fetched for the profile itself). Adapt reads its hashes
        // over `ADAPT_VALKEY`'s connection, else the same one.
        let access_env = if job.adapt_valkey() {
            match self.adapt_valkey_target() {
                Ok((_, e)) => e,
                Err(e) => {
                    // The store is unreachable: its section / column says so.
                    if let Some(tag) = adapt_tag {
                        let a = self.adapt.merge(Outcome::Adapt {
                            tag,
                            result: Err(e),
                        });
                        self.act(a);
                    }
                    return;
                }
            }
        } else if job.view() == ViewId::Valkey {
            match self.valkey_target() {
                Some((_, Ok(e))) => e,
                Some((_, Err(e))) => {
                    self.error = Some(e);
                    return;
                }
                None => {
                    self.note = Some("not connected: Enter on a connection connects".into());
                    return;
                }
            }
        } else {
            env.clone()
        };
        let source = if job.needs_creds(&access_env) {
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
        let conn_epoch = self.valkey_epoch;
        let reply = Reply {
            tx: self.tx.clone(),
            view,
            epoch,
            conn_epoch,
            page,
            export,
            adapt: adapt_tag.clone(),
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
                conn_epoch,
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
                        // An Adapt read answers its section with the
                        // failure (the others go on).
                        done.result = match adapt_tag {
                            Some(tag) => Ok(Outcome::Adapt {
                                tag,
                                result: Err(e.to_string()),
                            }),
                            None => Err(e.to_string()),
                        };
                        done.auth = Some(e);
                        reply.send(done);
                        return;
                    }
                },
                None => None,
            };
            let access = Access {
                env: access_env,
                creds,
            };
            let progress = move |o: Outcome| {
                let tx = progress_tx.lock().unwrap_or_else(|e| e.into_inner());
                let _ = tx.send(Done {
                    view,
                    epoch,
                    conn_epoch,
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
        if d.epoch != self.env_epoch
            || (d.view == ViewId::Valkey && d.conn_epoch != self.valkey_epoch)
        {
            // Started under another profile or Valkey connection (the
            // view was reset).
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
        // A credentials failure that came back as an Adapt answer (said
        // after the merge, which clears the error line).
        let adapt_auth = match (&d.auth, &d.result) {
            (Some(e), Ok(Outcome::Adapt { .. })) => Some(e.clone()),
            _ => None,
        };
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
        if let Some(e) = adapt_auth {
            if let AuthError::NotConfigured(m) = &e {
                self.auth_note = Some(m.clone());
            }
            self.error = Some(e.to_string());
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
                if !kind.is_write() || self.allow_writes {
                    self.mode = Mode::Form { kind, form };
                } else {
                    self.error = Some(READ_ONLY.into());
                }
            }
            Act::Batch(acts) => {
                for a in acts {
                    self.act(a);
                }
            }
            Act::Export(form) => {
                if self.export_cancel.is_some() {
                    self.note = Some("an export is running: Esc cancels it".into());
                } else {
                    self.mode = Mode::Export(form);
                }
            }
            Act::Connect(name) => self.connect(name),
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

    /// Adapt in front, remembering `from` to go back to.
    fn enter_adapt(&mut self, from: ViewId) {
        if from != ViewId::Adapt {
            self.adapt_from = from;
        }
        self.switch(ViewId::Adapt);
    }

    /// Leave Adapt for the view it was opened from.
    fn leave_adapt(&mut self) {
        self.switch(self.adapt_from);
    }

    fn submit_form(&mut self, kind: FormKind, form: Form) {
        match &kind {
            FormKind::DdbQuery { .. } => match self.dynamo.submit_query(form) {
                Ok(a) => self.act(a),
                Err(b) => {
                    let (e, mut form) = *b;
                    form.set_status(e);
                    self.mode = Mode::Form { kind, form };
                }
            },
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
                FormOutcome::Continue => {
                    if let FormKind::DdbQuery { desc, .. } = &kind {
                        views::dynamo::sync_query_form(&mut form, desc);
                    }
                    self.mode = Mode::Form { kind, form }
                }
            },
            Mode::Export(mut form) => match form.key(&key) {
                FormKey::Submit => self.submit_export(form),
                FormKey::Cancel => self.note = Some("cancelled".into()),
                FormKey::Continue => self.mode = Mode::Export(form),
            },
            Mode::ConnForm { old, mut form } => match form.handle_key(&key) {
                FormOutcome::Submit => self.submit_conn(old, form),
                FormOutcome::Cancel => self.note = Some("cancelled".into()),
                FormOutcome::Continue => {
                    sync_conn_form(&mut form);
                    self.mode = Mode::ConnForm { old, form }
                }
            },
            Mode::ConnDelete { name } => {
                if key.code == KeyCode::Char('y') {
                    let note = format!("removed Valkey connection {name}");
                    self.write_conn(note, move |s| s.remove(&name).map(|_| ()));
                } else {
                    self.note = Some("cancelled".into());
                }
            }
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
        // The "not configured" screens: `e` opens the profile in the
        // Settings tab; in Valkey `n` adds a connection.
        if self.not_configured(v).is_some() {
            match key.code {
                KeyCode::Char('e') => return self.edit_profile_in_settings(),
                KeyCode::Char('n') if v == ViewId::Valkey => return self.conn_form(None, None),
                _ => {}
            }
        }
        // The Valkey connections (left pane): `n` / `e` / `d`.
        if v == ViewId::Valkey && focus == Focus::Left && self.conn_key(&key) {
            return;
        }
        // The detail is a vim viewer: digits are counts, `?` searches
        // back, and a half-typed count / chord owns the next key.
        if focus == Focus::Detail
            && (matches!(key.code, KeyCode::Char('0'..='9' | '?')) || self.detail_pending(v))
        {
            return self.detail_key(key);
        }
        match key.code {
            KeyCode::Char(c @ '1'..='3') => {
                return self.switch(ViewId::ALL[(c as u8 - b'1') as usize]);
            }
            // Adapt is reached through `A` only: `[` from its leftmost
            // pane goes back to the view it was opened from.
            KeyCode::Char('[') if v == ViewId::Adapt && focus == Focus::Left => {
                return self.leave_adapt();
            }
            KeyCode::Char(']') => return self.move_focus(true),
            KeyCode::Char('[') => return self.move_focus(false),
            // Adapt's list: `s` cycles the order (export is the sections').
            KeyCode::Char('s') if v == ViewId::Adapt && focus == Focus::Left => {
                let a = self.adapt.cycle_sort();
                return self.act(a);
            }
            // A Valkey key: Adapt (on that provider when the key is under
            // the live prefix) - the view's only way in.
            KeyCode::Char('A') if focus == Focus::Middle && v == ViewId::Valkey => {
                return self.open_in_adapt();
            }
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
                if v == ViewId::Valkey && focus == Focus::Left {
                    // Another process (the CLI) may have added one.
                    self.conns_wanted = true;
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
            KeyCode::Char('Q') => {
                let a = self.view_mut(v).query(focus);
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
                // Adapt's list with nothing to close: back to the view
                // `A` came from.
                if v == ViewId::Adapt && f == Focus::Left && matches!(a, Act::None) {
                    return self.leave_adapt();
                }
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
            // DynamoDB: `n` is the next page too (`LastEvaluatedKey`).
            KeyCode::Char('n') if f == Focus::Middle && v == ViewId::Dynamo => {
                match self.view_ref(v).next_page() {
                    Some(job) if !self.view_ref(v).base().paging => self.run(job),
                    Some(_) => {}
                    None => self.note = Some("that is everything".into()),
                }
            }
            _ => {}
        }
        if matches!(
            key.code,
            KeyCode::Char('j' | 'k' | 'g' | 'G')
                | KeyCode::Down
                | KeyCode::Up
                | KeyCode::PageDown
                | KeyCode::PageUp
                | KeyCode::Home
                | KeyCode::End
        ) {
            let a = self.view_mut(v).moved(f);
            self.act(a);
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

    fn detail_pending(&self, v: ViewId) -> bool {
        self.view_ref(v)
            .base()
            .detail
            .as_ref()
            .is_some_and(|d| d.view.keys.is_pending())
    }

    /// The detail pane has the keys (counts and `?` are its own then).
    fn detail_focused(&self) -> bool {
        let base = self.view_ref(self.view).base();
        base.focus == Focus::Detail && base.detail.is_some()
    }

    fn detail_key(&mut self, key: KeyEvent) {
        let v = self.view;
        // Adapt: `Enter` on a section's row opens it over the section.
        if v == ViewId::Adapt
            && key.code == KeyCode::Enter
            && let Some(line) = self
                .adapt
                .base
                .detail
                .as_ref()
                .filter(|d| !d.typing() && !d.view.keys.is_pending() && !self.adapt.drilled())
                .map(|d| d.view.cursor)
            && let Some(a) = self.adapt.enter(line)
        {
            return self.act(a);
        }
        let drilled = v == ViewId::Adapt && self.adapt.drilled();
        let Some(d) = self.view_mut(v).base_mut().detail.as_mut() else {
            self.view_mut(v).base_mut().focus = Focus::Middle;
            return;
        };
        match d.key(key) {
            DetailAct::None => {}
            DetailAct::Back if drilled => {
                self.adapt.pop_drill();
            }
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
            DetailAct::MoreKv(key, at, len) => {
                if self.view_ref(v).base().loading == 0 {
                    self.note = Some(format!("reading more of {key}..."));
                    self.run(Job::KvMore { key, at, len });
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
        if self.view == ViewId::Valkey
            && let Some((name, Ok(_))) = self.valkey_target()
            && (self.valkey_conn.is_some()
                || !self.conns.is_empty()
                || self.valkey.conn_count() > 0)
        {
            s.push_str(&format!("  valkey:{name}"));
        }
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
            ViewId::Valkey => match self.valkey_env().map(|e| valkey::target_from_env(&e)) {
                Some(Ok(t)) => t.iam.is_none() || aws,
                _ => false,
            },
            ViewId::Adapt => aws && self.adapt.cfg.is_some(),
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
                "  or a Ping SSO login (SAML, then STS AssumeRoleWithSAML):".into(),
                "  CLOUD_LOGIN_URL         e.g. https://sso.example/idp/startSSO.ping?...".into(),
                "  CLOUD_USER CLOUD_PASSWORD, CLOUD_ROLE CLOUD_ACCOUNT (pick the role)".into(),
                "  or a login command (prints credential-process JSON):".into(),
                "  CLOUD_LOGIN_CMD         e.g. my-login {user} {role} {account}".into(),
                "  CLOUD_USER CLOUD_PASSWORD CLOUD_ROLE CLOUD_ACCOUNT".into(),
                "                          (fill {user} {password} {role} {account})".into(),
                "  CLOUD_TOKEN_TTL_MIN     (optional: 55 when it prints no Expiration)".into(),
                endpoint.to_string(),
            ];
            // This profile's case, in words (account fields without a
            // login command, a key id without its secret, no region).
            let why = auth::not_configured_reason(env);
            let missing = env.region().is_none() || self.source.is_none();
            if (missing || self.auth_note.is_some()) && !why.is_empty() {
                l.push(String::new());
                l.extend(wrap_words(&why, 70));
            }
            if let Some(n) = &self.auth_note
                && *n != why
            {
                l.push(String::new());
                l.extend(wrap_words(&format!("credentials: {n}"), 70));
            }
            (missing || self.auth_note.is_some()).then_some(l)
        };
        let edit = format!("  e  edit profile `{p}` in the Settings tab");
        let with_edit = |mut l: Vec<String>| {
            l.push(String::new());
            l.push(edit.clone());
            l
        };
        match v {
            // With stored connections the panes stay up: the left lists
            // them, and a connection's problem is the status line's.
            ViewId::Valkey if !self.conns.is_empty() => None,
            ViewId::Valkey => match valkey::target_from_env(env) {
                Err(_) => Some(vec![
                    "No Valkey connection yet.".into(),
                    String::new(),
                    "  n  add a connection: alias, host, port, user, password,".into(),
                    "     timeout and TLS, into one of two sections:".into(),
                    "     [aws]     ElastiCache: TLS always on; the password is the".into(),
                    "               cluster's auth token, or IAM auth on: a token".into(),
                    format!("               signed with profile `{p}`'s cloud credentials"),
                    "     [manual]  user and password typed; TLS as you set it".into(),
                    String::new(),
                    "  or: kludge cloud valkey add <name> --aws|--manual --host <h> ...".into(),
                    format!("  e  edit profile `{p}` in the Settings tab (its cloud credentials)"),
                ]),
                Ok(t) if t.iam.is_some() => creds_lines(
                    "Valkey IAM auth",
                    "  (the token is signed for VALKEY_USER on VALKEY_CACHE)",
                )
                .map(with_edit),
                Ok(_) => None,
            },
            ViewId::S3 => creds_lines(
                "S3",
                "  S3_ENDPOINT             (optional: MinIO / LocalStack)",
            )
            .map(with_edit),
            ViewId::Dynamo => creds_lines(
                "DynamoDB",
                "  DYNAMODB_ENDPOINT       (optional: DynamoDB Local)",
            )
            .map(with_edit),
            ViewId::Adapt => {
                let missing = adapt::AdaptConfig::from_env(env).err();
                let creds = creds_lines(
                    "Adapt (DynamoDB)",
                    "  DYNAMODB_ENDPOINT       (optional: DynamoDB Local)",
                );
                if missing.is_none() && creds.is_none() {
                    return None;
                }
                let mut l = Vec::new();
                if let Some(m) = missing {
                    l.push(format!(
                        "Adapt needs these keys in profile `{p}` (env section; http is the fallback):"
                    ));
                    l.push(String::new());
                    l.extend(m.iter().map(|x| format!("  {x}")));
                    l.push(String::new());
                    l.push("  optional:".into());
                    l.push(format!(
                        "  {:<22} a Valkey connection alias (default: the Valkey view's)",
                        adapt::KEY_VALKEY
                    ));
                    l.push(format!(
                        "  {:<22} label:table:keyattr[:gsi],... (more tables by provider id)",
                        adapt::KEY_EXTRA_TABLES
                    ));
                    for (k, d) in adapt::INDEX_KEYS {
                        l.push(format!("  {k:<22} index name (default {d})"));
                    }
                }
                if let Some(c) = creds {
                    if !l.is_empty() {
                        l.push(String::new());
                    }
                    l.extend(c);
                }
                Some(with_edit(l))
            }
        }
    }

    fn render_strip(&self, frame: &mut Frame, area: Rect) {
        let mut spans = vec![Span::raw(" ")];
        // Adapt has no digit: it is in the strip only while it is open.
        for v in ViewId::ALL {
            if v == ViewId::Adapt && self.view != ViewId::Adapt {
                continue;
            }
            let label = if v == ViewId::Adapt {
                format!(" {} ", v.label())
            } else {
                format!(" {} {} ", v.index() + 1, v.label())
            };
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
        let widths = self.view_ref(v).widths();
        // Adapt: a row above the panes for the provider list's column
        // names (drawn over the list's width once it is laid out).
        let whole = area;
        let header = (v == ViewId::Adapt && area.height > 3).then_some(Rect { height: 1, ..area });
        let area = match header {
            Some(_) => Rect {
                y: area.y + 1,
                height: area.height - 1,
                ..area
            },
            None => area,
        };
        let left_title = format!("{}{busy}", self.view_ref(v).left_title());
        let mid_title = format!("{}{busy}", self.view_ref(v).mid_title());
        let mid_hint = self.view_ref(v).mid_hint();
        let base = self.view_mut(v).base_mut();
        let focus = base.focus;
        // `f`: the detail takes the whole body.
        if let Some(d) = base.detail.as_mut()
            && d.view.full
        {
            d.render(frame, whole, focus == Focus::Detail);
            return;
        }
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(widths.map(Constraint::Percentage))
            .split(area);
        if let Some(row) = header {
            let w = cols[0].width.saturating_sub(2);
            frame.render_widget(
                Paragraph::new(Line::styled(
                    sanitize(&views::adapt::header(), 0, w as usize),
                    Style::default().fg(Color::DarkGray),
                )),
                Rect {
                    x: row.x + 1,
                    width: w,
                    ..row
                },
            );
        }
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
            Mode::ConnForm { form, .. } => form.render(frame, rows[1]),
            Mode::ConnDelete { name } => profile_grid::render_confirm(
                frame,
                rows[1],
                &sanitize(&format!("remove Valkey connection {name}?"), 0, 400),
            ),
        }
    }

    fn handle_event(&mut self, event: &Event) {
        match event {
            Event::Key(k) if k.kind != KeyEventKind::Release => self.handle_key(*k),
            Event::Paste(text) => match &mut self.mode {
                Mode::Form { form, .. } | Mode::ConnForm { form, .. } => form.paste(text),
                Mode::Export(form) => form.paste(text),
                _ => {
                    let f = self.focus();
                    let base = self.view_mut(self.view).base_mut();
                    if let Some(p) = base.pane_mut(f)
                        && let Some((kind, q)) = p.prompt.as_mut()
                    {
                        q.push_str(&kludge_tab_api::paste_line(text));
                        if *kind == Prompt::Filter {
                            let q = q.clone();
                            p.set_filter(&q);
                        }
                    } else if let Some(d) = base.detail.as_mut() {
                        d.paste(text);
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
        // The Valkey connections: read on first sight, after a write
        // here (the generation moved) and on `R` in the left pane.
        if self.conn_store.is_some()
            && self.conn_rx.is_none()
            && (self.conns_wanted || self.conns_gen != connections::generation())
        {
            self.load_conns();
            changed = true;
        }
        changed |= self.merge_conns();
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
                let a = view.initial_act();
                self.act(a);
                changed = true;
            }
        }
        // Adapt: the visible rows' lazy columns (newest install, cache
        // metadata), each asked once.
        if v == ViewId::Adapt && self.configured(v) && !waiting {
            for job in self.adapt.wanted() {
                self.run(job);
                changed = true;
            }
        }
        changed
            || self.in_flight() > 0
            || self.env_rx.is_some()
            || self.login_rx.is_some()
            || self.conn_rx.is_some()
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending.take()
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

    /// The full-size detail captures keys for its viewer but types none:
    /// the global leader chords apply there. Not while a modal, a prompt
    /// or the detail's own search / filter line has the keys.
    fn allows_leader(&self) -> bool {
        if !matches!(self.mode, Mode::Normal) {
            return false;
        }
        let base = self.view_ref(self.view).base();
        base.left.prompt.is_none()
            && base.mid.prompt.is_none()
            && base.detail.as_ref().is_some_and(|d| !d.typing())
    }

    fn claims_digit_key(&self, c: char) -> bool {
        // The detail takes every digit as a count (a vim viewer).
        !self.captures_input() && (matches!(c, '1'..='3') || self.detail_focused())
    }

    fn claims_help_key(&self) -> bool {
        // `?` is the Valkey value search, and the detail's backward
        // search; F1 / `<leader> ?` still help.
        self.view == ViewId::Valkey || self.detail_focused()
    }

    /// The focused pane / popup's keys, short.
    fn hint_row(&self) -> Vec<(&'static str, &'static str)> {
        kludge_tab_api::here_hints(self.here().1)
    }

    /// The `?` modal's Here section for the focused pane / popup.
    fn help_here(&self) -> HelpSection {
        let (title, rows) = self.here();
        kludge_tab_api::here_section(title, rows)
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
                    (
                        "A",
                        "Valkey key: the Adapt view (its only way in), on that provider when the key is under ADAPT_LIVE_PREFIX",
                    ),
                    ("] / [", "Next / previous pane: left, middle, detail"),
                    ("j/k  g/G  PgDn/PgUp", "Move in the list"),
                    (
                        "h j k l w b e 0 $ gg G { } % v V y yy Y / ? n N",
                        "The detail is a read-only vim viewer (also over a . filter and a ? hit); digits are counts there",
                    ),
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
                    ("y", "Copy the row (list); in the detail yy / v V y / Y"),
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
                    (
                        "n / e / d (Valkey, left)",
                        "Add / edit / remove a Valkey connection (a form: alias, host, port, user, password, timeout, TLS); Enter connects",
                    ),
                    ("e (not configured)", "Open the profile in the Settings tab"),
                ],
            },
            HelpSection {
                title: "Cloud detail",
                bindings: vec![
                    (
                        "h j k l w b e W B E 0 ^ $",
                        "vim motions over the shown value (read-only); counts: 3j",
                    ),
                    (
                        "gg G { } % PgUp PgDn zz",
                        "Top / bottom, paragraphs, the matching bracket, a page, centre",
                    ),
                    ("z a/o/c/M/R", "Fold: toggle / open / close / all / none"),
                    (
                        "/ ?  n / N",
                        "Search the value forward / back; next / previous hit",
                    ),
                    (
                        "v / V  y  yy  Y",
                        "Select chars / lines and copy; the line; the whole value",
                    ),
                    ("f", "Full size (f / q / Esc back)"),
                    (".", "JSON path filter (.a.b[0]; . alone clears)"),
                    ("r", "DynamoDB item: raw attribute-typed JSON / plain"),
                    ("m", "S3 object: read the next 1 MB"),
                    (
                        "z h / z l",
                        "Scroll sideways; h at column 0 (or Backspace) goes back",
                    ),
                ],
            },
            HelpSection {
                title: "Cloud Adapt",
                bindings: vec![
                    (
                        "A (Valkey keys)",
                        "Providers across the provider store, RBAC, installs, runtime registry and Valkey (read-only)",
                    ),
                    (
                        "Esc / [ (list)",
                        "Back to the view Adapt was opened from (Esc clears a filter first)",
                    ),
                    ("Enter (list)", "Open the provider: its sections"),
                    ("/ (list)", "Filter by name / id / change group"),
                    ("s (list)", "Sort: name, updated, last install"),
                    (
                        "R",
                        "List: read every store again; sections: the provider again",
                    ),
                    ("j / k (sections)", "Show a section in the detail"),
                    (
                        "Enter (detail)",
                        "Versions: diff the mappings against $LATEST; an install / runtime row / cache field / mapping / row: open it (Esc back)",
                    ),
                    (
                        "s (sections / detail)",
                        "Export the combined provider JSON or the section",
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

impl CloudTab {
    /// The focused pane / popup's "Here" table and its title.
    fn here(&self) -> (&'static str, &'static [kludge_tab_api::HereKey]) {
        match &self.mode {
            Mode::Form {
                kind: FormKind::DdbQuery { .. },
                ..
            } => return ("Here: query form", CLOUD_QUERY_HERE),
            Mode::Form { .. } | Mode::ConnForm { .. } | Mode::Export(_) => {
                return ("Here: form", CLOUD_FORM_HERE);
            }
            Mode::Confirm { .. } | Mode::ConnDelete { .. } => {
                return ("Here: confirm", CLOUD_CONFIRM_HERE);
            }
            Mode::Normal => {}
        }
        let v = self.view;
        if self.env.is_some() && self.not_configured(v).is_some() {
            return if v == ViewId::Valkey {
                ("Here: Valkey not configured", CLOUD_VALKEY_UNSET_HERE)
            } else if v == ViewId::Adapt {
                ("Here: Adapt not configured", CLOUD_ADAPT_UNSET_HERE)
            } else {
                ("Here: not configured", CLOUD_UNSET_HERE)
            };
        }
        if v == ViewId::Adapt {
            let base = self.adapt.base();
            if base.pane(base.focus).is_some_and(|p| p.prompt.is_some()) {
                return ("Here: prompt", CLOUD_PROMPT_HERE);
            }
            return match base.focus {
                Focus::Left => ("Here: Adapt providers", CLOUD_ADAPT_LIST_HERE),
                Focus::Middle => ("Here: Adapt sections", CLOUD_ADAPT_SECTIONS_HERE),
                Focus::Detail => ("Here: Adapt detail", CLOUD_ADAPT_DETAIL_HERE),
            };
        }
        let base = self.view_ref(v).base();
        if base.pane(base.focus).is_some_and(|p| p.prompt.is_some()) {
            return ("Here: prompt", CLOUD_PROMPT_HERE);
        }
        match (v, base.focus) {
            (_, Focus::Detail) => ("Here: detail", CLOUD_DETAIL_HERE),
            (ViewId::Valkey, Focus::Left) => ("Here: Valkey connections", CLOUD_VALKEY_LEFT_HERE),
            (ViewId::Valkey, _) => ("Here: Valkey keys", CLOUD_VALKEY_MID_HERE),
            (ViewId::S3, Focus::Left) => ("Here: S3 buckets", CLOUD_LEFT_HERE),
            (ViewId::S3, _) => ("Here: S3 objects", CLOUD_S3_MID_HERE),
            (ViewId::Dynamo, Focus::Left) => ("Here: DynamoDB tables", CLOUD_LEFT_HERE),
            (ViewId::Dynamo, _) => ("Here: DynamoDB items", CLOUD_DDB_MID_HERE),
            (ViewId::Adapt, _) => ("Here: Adapt", CLOUD_ADAPT_LIST_HERE),
        }
    }
}

/// The Valkey connection form's fields, in order.
mod conn_field {
    pub const ALIAS: usize = 0;
    pub const SECTION: usize = 1;
    pub const HOST: usize = 2;
    pub const PORT: usize = 3;
    pub const USER: usize = 4;
    pub const PASSWORD: usize = 5;
    pub const TIMEOUT: usize = 6;
    pub const TLS: usize = 7;
    pub const IAM: usize = 8;
    pub const CACHE: usize = 9;
    pub const SERVERLESS: usize = 10;
}

/// The connection form after a key: `aws` has TLS on for good and an
/// `IAM auth` toggle - on, the password is off (the token is signed) and
/// the user is required on submit and `cache name` (the ElastiCache cache
/// the token is signed for; empty = the host's first label) is editable;
/// off, the password is the cluster's auth token. `manual`: password and
/// TLS editable, no IAM, no cache name.
fn sync_conn_form(form: &mut Form) {
    use conn_field::*;
    if ConnAuth::parse(form.value(SECTION)) == Some(ConnAuth::Aws) {
        form.set_on(TLS, true);
        form.set_disabled(TLS, Some("aws: always on"));
        form.set_disabled(IAM, None);
        let note = form.is_on(IAM).then_some("- IAM token -");
        form.set_disabled(PASSWORD, note);
        let cache = (!form.is_on(IAM)).then_some("IAM auth only");
        form.set_disabled(CACHE, cache);
        form.set_disabled(SERVERLESS, cache);
    } else {
        form.set_disabled(PASSWORD, None);
        form.set_disabled(TLS, None);
        form.set_on(IAM, false);
        form.set_disabled(IAM, Some("manual: n/a"));
        form.set_disabled(CACHE, Some("manual: n/a"));
        form.set_disabled(SERVERLESS, Some("manual: n/a"));
    }
}

/// The Cloud tab's "Here" keys per pane / popup: `(key, short, full)`.
const CLOUD_VALKEY_LEFT_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "j / k",
        "move",
        "Connections (@ = this session's), then namespaces",
    ),
    (
        "Enter",
        "connect / open",
        "Connect to the connection; on a namespace, list its keys",
    ),
    (
        "n",
        "add",
        "Add a Valkey connection (alias, section, host, port, user, password, timeout, TLS, IAM auth, cache name, serverless), section from the cursor",
    ),
    (
        "e",
        "edit",
        "Edit the connection (the profile's own: open it in Settings)",
    ),
    ("d", "remove", "Remove the stored connection (y confirms)"),
    ("/", "filter", "Filter the list live"),
    ("R", "re-read", "Re-read the connections and the keys"),
    ("] / [", "panes", "Next / previous pane"),
    ("1 / 2 / 3", "views", "Valkey / S3 / DynamoDB"),
];

const CLOUD_VALKEY_MID_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Keys (type and TTL fill in)"),
    ("Enter / l", "open", "The key's value in the detail"),
    ("/", "filter", "Filter live; Enter also sets SCAN MATCH"),
    (
        "?",
        "value search",
        "Search the listed keys' values (Esc cancels)",
    ),
    (
        "G / m",
        "load all / more",
        "Keep loading pages / the next page",
    ),
    ("y", "copy", "Copy the key"),
    (
        "s",
        "export",
        "Export the listed keys {key, type, ttl, value}",
    ),
    ("h / [", "connections", "The left pane"),
    ("R", "re-read", "SCAN again"),
    (
        "A",
        "adapt",
        "The Adapt view: on this provider for a key under ADAPT_LIVE_PREFIX, else the list (Esc / [ back)",
    ),
    ("1 / 2 / 3", "views", "Valkey / S3 / DynamoDB"),
];

const CLOUD_LEFT_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "j / k",
        "move",
        "Buckets / tables (S3_BUCKETS / DYNAMODB_TABLES when set: configured)",
    ),
    ("Enter / l", "open", "List its objects / items"),
    ("/", "filter", "Filter live"),
    ("y", "copy", "Copy the name"),
    ("R", "re-read", "List again"),
    ("] / [", "panes", "Next / previous pane"),
    ("1 / 2 / 3", "views", "Valkey / S3 / DynamoDB"),
];

const CLOUD_S3_MID_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Prefixes and objects"),
    (
        "Enter / l",
        "open",
        "A prefix: into it; an object: its body in the detail",
    ),
    (
        "h / Backspace",
        "up",
        "Up a prefix; at the top, the buckets",
    ),
    ("/", "filter", "Filter live"),
    (
        "G / m",
        "load all / more",
        "Keep loading pages / the next page",
    ),
    ("s", "export", "Export the listing"),
    (
        "D / P",
        "delete / put",
        "Delete the object / put a local file ([cloud] allow_writes)",
    ),
    ("y", "copy", "Copy the key"),
    ("1 / 2 / 3", "views", "Valkey / S3 / DynamoDB"),
];

const CLOUD_DDB_MID_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Items of the scan / filter / query"),
    (
        "Enter / l",
        "open",
        "The item in the detail (r there: raw typed JSON)",
    ),
    (
        "/",
        "filter",
        "Filter the items' JSON live; Enter on an expression (status = \"a\" AND age > 3) scans with it",
    ),
    (
        "Q",
        "query",
        "Query the table or an index: key condition, filter, limit, order, consistent",
    ),
    (
        "Esc",
        "back to the scan",
        "Clear the text filter, then the query / filter expression",
    ),
    (
        "G / m / n",
        "load all / more",
        "Keep loading batches / the next batch (a query: the next page)",
    ),
    (
        "s",
        "export",
        "Export all / the selected items as jsonl / csv",
    ),
    (
        "D / P",
        "delete / put",
        "Delete the item / put one ([cloud] allow_writes)",
    ),
    ("h", "tables", "Back to the tables"),
    ("1 / 2 / 3", "views", "Valkey / S3 / DynamoDB"),
];

const CLOUD_ADAPT_LIST_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "j / k",
        "move",
        "Providers: $LATEST records joined by name with the live Valkey keys",
    ),
    (
        "Enter / l",
        "open",
        "The provider's sections (each store read on its own)",
    ),
    ("/", "filter", "Filter by name / id / change group"),
    ("s", "sort", "Sort by name / updated / last install"),
    (
        "y",
        "copy",
        "Copy the provider id (the name for a Valkey-only one)",
    ),
    (
        "R",
        "re-read",
        "Read the provider list, Valkey keys and registry again",
    ),
    ("]", "sections", "Next pane: the provider's sections"),
    (
        "Esc / [",
        "back",
        "Back to the view Adapt was opened from (Esc clears a filter first)",
    ),
    ("1 / 2 / 3", "views", "Valkey / S3 / DynamoDB"),
];

const CLOUD_ADAPT_SECTIONS_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "j / k",
        "section",
        "Overview, Access, Versions, Installs, Runtime, Cache, Mappings, Health, Artifact, extras",
    ),
    ("Enter / l / ]", "detail", "Into the section's text"),
    ("s", "export", "The combined provider JSON, or this section"),
    ("y", "copy", "Copy the section's text"),
    ("R", "re-read", "Read the provider's stores again"),
    ("h / [", "providers", "Back to the list"),
    ("1 / 2 / 3", "views", "Valkey / S3 / DynamoDB"),
];

const CLOUD_ADAPT_DETAIL_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "Enter",
        "open row",
        "Versions: diff the mappings against $LATEST; install / runtime row / cache field / mapping / extra row: the whole of it",
    ),
    (
        "h j k l w b e 0 $",
        "move",
        "vim motions over the section (read-only; counts: 3j)",
    ),
    (
        "/ ? n N",
        "search",
        "Search forward / back; next / previous hit",
    ),
    (
        "v V y  yy  Y",
        "copy",
        "Select chars / lines and copy; the line; the whole text",
    ),
    (
        "f",
        "full size",
        "The detail over the whole tab (f / q / Esc back)",
    ),
    (
        "s",
        "export",
        "The combined provider JSON, or what is shown",
    ),
    (
        "h at col 0 / Esc",
        "back",
        "Back from an opened row, then to the sections",
    ),
];

const CLOUD_DETAIL_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "h j k l w b e 0 $",
        "move",
        "vim motions over the shown value (read-only; W B E ^ too, counts: 3j)",
    ),
    (
        "gg G { } % PgUp PgDn zz",
        "jump",
        "Top / bottom, paragraphs, the matching bracket, a page, centre",
    ),
    ("za zM zR", "fold", "Toggle / close all / open all"),
    (
        "/ ? n N",
        "search",
        "Search the value forward / back; next / previous hit",
    ),
    (
        "v V y  yy  Y",
        "copy",
        "Select chars / lines and copy; the line; the whole value (the filtered one after .)",
    ),
    (
        "f",
        "full size",
        "The detail over the whole tab (f / q / Esc back)",
    ),
    (
        ".",
        "JSON filter",
        "The value at a path (.a.b[0]; . alone clears)",
    ),
    ("r", "raw", "DynamoDB: raw attribute-typed JSON / plain"),
    (
        "m",
        "more",
        "S3: read the next 1 MB; a Valkey list / set / zset: the next 200",
    ),
    (
        "Enter",
        "open row",
        "A Valkey hash / list / set / zset / stream row: its value full size (Esc back)",
    ),
    (
        ". (table)",
        "filter rows",
        "A Valkey table: only the rows whose field / index / score / id holds the text",
    ),
    (
        "h at col 0 / Backspace / Esc",
        "back",
        "Back to the list (digits are counts here: [ first to switch views)",
    ),
];

const CLOUD_ADAPT_UNSET_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "e",
        "edit profile",
        "Open the profile in the Settings tab to set the Adapt keys",
    ),
    ("Esc / [", "back", "Back to the view Adapt was opened from"),
    ("1 / 2 / 3", "views", "Valkey / S3 / DynamoDB"),
    ("R", "retry", "Try the login again"),
];
const CLOUD_UNSET_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "e",
        "edit profile",
        "Open the profile in the Settings tab to set the keys",
    ),
    ("1 / 2 / 3", "views", "Valkey / S3 / DynamoDB"),
    ("R", "retry", "Try the login again"),
];

const CLOUD_VALKEY_UNSET_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "n",
        "add connection",
        "Add a Valkey connection: [aws] (ElastiCache: TLS, password or IAM auth) or [manual] (user / password, TLS toggle)",
    ),
    (
        "e",
        "edit profile",
        "Open the profile in the Settings tab (its cloud credentials)",
    ),
    ("1 / 2 / 3", "views", "Valkey / S3 / DynamoDB"),
];

const CLOUD_PROMPT_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "query",
        "The filter (applied live) or the value search",
    ),
    (
        "Enter",
        "keep / search",
        "Keep the filter (Valkey: SCAN MATCH) / run the value search",
    ),
    ("Esc", "clear", "Clear the filter / drop the search"),
];

const CLOUD_FORM_HERE: &[kludge_tab_api::HereKey] = &[
    ("type", "edit", "The field's text"),
    (
        "t / Left / Right",
        "flip",
        "A [x] toggle or a choice (section): flip it; y / n set a toggle",
    ),
    ("Tab / S-Tab", "next field", "Move between the fields"),
    ("Enter", "submit", "Save / run it"),
    ("Esc", "cancel", "Nothing changes"),
];

const CLOUD_QUERY_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "Left / Right",
        "choose",
        "index (the table or a GSI / LSI), sort-key condition, order",
    ),
    (
        "type",
        "values",
        "Key values (\"...\" forces a string; else the key's type), filter expression, limit",
    ),
    (
        "y / n",
        "consistent",
        "Consistent read on / off (table and LSI)",
    ),
    ("Tab / S-Tab", "next field", "Move between the fields"),
    (
        "Enter",
        "query",
        "Run it: the items pane shows the results (n: next page)",
    ),
    ("Esc", "cancel", "Nothing changes"),
];

const CLOUD_CONFIRM_HERE: &[kludge_tab_api::HereKey] = &[
    ("y", "yes", "Do it"),
    ("any other key", "cancel", "Nothing changes"),
];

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

/// `text` broken at spaces into lines of at most `w` chars (a longer
/// word gets a line of its own).
fn wrap_words(text: &str, w: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > w {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests;
