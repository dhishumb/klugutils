//! Desktop notices: what a window does with `ServerMsg::Notice`, a
//! command finishing or a program asking for attention in a pane nobody
//! is looking at. plyd decides that one should go up and sends it to one
//! window; `deliver` says whether that window draws it as its own toast
//! (`crate::toast`, when it is in front), puts it on the desktop (when
//! it isn't), or both; this module does the desktop half.
//!
//! - **macOS, in Plyterm.app:** Plyterm's own banner, through the
//!   UserNotifications framework (`notify_macos`), so it carries
//!   Plyterm's name and icon and is switched under Plyterm in System
//!   Settings › Notifications. Up to 3.25 every notice went through
//!   `osascript`, which posts as Script Editor: an app nobody had granted
//!   or could find in Notifications, so macOS dropped them without a
//!   word. Permission is asked the first time a notice is about to go up,
//!   never at startup, and that notice waits for the answer (`route`).
//!   The answer is kept for the process and read again at most once a
//!   minute (`SETTINGS_EVERY`), so a later switch in System Settings
//!   takes without a restart.
//! - **macOS otherwise** (no bundle, the framework refused, permission
//!   denied): `osascript`'s `display notification`, as before. The text
//!   goes in as arguments to a fixed script (`on run argv`), never
//!   spliced into the script, so nothing a program prints can become
//!   AppleScript.
//! - **Linux:** `notify-send`, when it is installed; nothing otherwise.
//!
//! Never in the way: the command runs on a thread of its own with its
//! output thrown away, is killed if it hasn't finished in
//! `RUN_TIMEOUT`, only `MAX_IN_FLIGHT` run at once, and at most
//! `MAX_PER_MINUTE` go up a minute — the rest are dropped (their marks
//! still show on the tabs). The framework answers on threads of its own;
//! the answers come back as `NoticeEvent`s through the event loop, and
//! nothing here waits for them. Any failure is logged and forgotten.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ply_protocol::{Notice, NoticeKind};

const RUN_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_IN_FLIGHT: usize = 2;
const MAX_PER_MINUTE: usize = 6;
/// A command line longer than this is cut with `…` on a desktop banner,
/// which shows a line or two of body.
const CMD_MAX: usize = 60;
/// The same in the window's toast, whose body wraps over four lines of
/// about fifty: most of a long command line shows, and the toast cuts
/// the rest itself.
const TOAST_CMD_MAX: usize = 200;

/// Runs the notifier program. The real one spawns it; tests record.
pub trait Runner: Send + Sync {
    fn run(&self, program: &str, args: &[String]);
}

/// Spawns the program detached from the window's stdio and reaps it.
pub struct SystemRunner {
    in_flight: Arc<AtomicUsize>,
    timeout: Duration,
}

impl Runner for SystemRunner {
    fn run(&self, program: &str, args: &[String]) {
        if self.in_flight.load(Ordering::Acquire) >= MAX_IN_FLIGHT {
            tracing::debug!(program, "desktop notice dropped: others still running");
            return;
        }
        let child = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                tracing::debug!(program, error = %e, "desktop notice not sent");
                return;
            }
        };
        let in_flight = self.in_flight.clone();
        let timeout = self.timeout;
        in_flight.fetch_add(1, Ordering::AcqRel);
        let spawned = std::thread::Builder::new()
            .name("ply-notice".into())
            .spawn(move || {
                let deadline = Instant::now() + timeout;
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) | Err(_) => break,
                        Ok(None) if Instant::now() >= deadline => {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                        Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                    }
                }
                in_flight.fetch_sub(1, Ordering::AcqRel);
            });
        if spawned.is_err() {
            // No thread to reap it: it is reaped when the window exits.
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// Which notifier this platform has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    /// Linux and the BSDs: `notify-send`, at this path.
    NotifySend,
    None,
}

impl Platform {
    fn here() -> (Self, Option<String>) {
        if cfg!(target_os = "macos") {
            return (Platform::MacOs, Some("/usr/bin/osascript".into()));
        }
        match which("notify-send") {
            Some(p) => (Platform::NotifySend, Some(p)),
            None => (Platform::None, None),
        }
    }
}

/// `name` on `$PATH`, if it is there and executable.
fn which(name: &str) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| {
            std::fs::metadata(p)
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        })
        .map(|p| p.to_string_lossy().into_owned())
}

/// The three lines of a notice: what happened in which tab, where
/// exactly, and the details (what ran and for how long, or the
/// program's own words).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub title: String,
    pub place: String,
    pub body: String,
}

/// `42s`, `3m 12s`, `1h 4m`.
pub fn duration(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {}s", s / 60, s % 60),
        s => format!("{}h {}m", s / 3600, (s % 3600) / 60),
    }
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        let mut t: String = s.chars().take(max - 1).collect();
        t.push('…');
        t
    } else {
        s.to_string()
    }
}

/// What a notice says, the tab first, as the tab bar names it: "build
/// finished" / "build failed (exit 1)" / "build wants attention";
/// where: "work · build · pane 1" ("tab 2" and "pane 1" without names);
/// and what: "cargo test · ran 3m 12s", "claude · ran 4m 12s", or the
/// program's own title and text. For a desktop banner: the command line
/// cut at `CMD_MAX`.
pub fn text(n: &Notice) -> Text {
    text_cut(n, CMD_MAX)
}

/// The same for the window's own toast, which has room for more of a
/// command line (`TOAST_CMD_MAX`).
pub fn toast_text(n: &Notice) -> Text {
    text_cut(n, TOAST_CMD_MAX)
}

fn text_cut(n: &Notice, cmd_max: usize) -> Text {
    let tab_num = (n.tab + 1).to_string();
    let tab = if n.tab_name.is_empty() || n.tab_name == tab_num {
        format!("tab {tab_num}")
    } else {
        n.tab_name.clone()
    };
    let pane = if n.pane_name.is_empty() {
        format!("pane {}", n.pane_index)
    } else {
        n.pane_name.clone()
    };
    let place = format!("{} · {tab} · {pane}", n.session);
    let label = crate::app::tab_label(n.tab as usize, &n.tab_name);
    // "cargo test · ran 3m 12s", or just the time when nothing says what
    // ran.
    let ran = |what: &str, secs: u64| {
        let took = format!("ran {}", duration(secs));
        match what.trim() {
            "" => took,
            w => format!("{} · {took}", cut(w, cmd_max)),
        }
    };
    let (title, body) = match &n.kind {
        NoticeKind::Done { exit, secs, cmd } => {
            let title = match exit {
                Some(c) if *c != 0 => format!("{label} failed (exit {c})"),
                _ => format!("{label} finished"),
            };
            (title, ran(cmd, *secs))
        }
        NoticeKind::Quiet { process, secs } => (format!("{label} went quiet"), ran(process, *secs)),
        NoticeKind::Attention { title, body } => {
            let words = match (title.trim(), body.trim()) {
                ("", "") => "bell".to_string(),
                (t, "") => t.to_string(),
                ("", b) => b.to_string(),
                (t, b) => format!("{t}: {b}"),
            };
            (format!("{label} wants attention"), words)
        }
    };
    Text { title, place, body }
}

/// Where a notice shows, in the window plyd sent it to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// The window's own toast, now. No banner: the window is in front,
    /// and a banner too would say it twice.
    Toast,
    /// A macOS / notify-send banner only (toasts are off).
    Desktop,
    /// A banner now, and a toast waiting for the window to come back to
    /// the front, so it is there when the user is.
    DesktopAndQueue,
    /// Only the waiting toast (the desktop is off).
    Queue,
    Nothing,
}

/// Where the user is, as far as one notice is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Looking {
    /// This window has the keyboard and shows the notice's tab.
    AtItsTab,
    /// This window has the keyboard and shows another tab.
    Elsewhere,
    /// This window is in the background (plyd sends to the focused
    /// window if there is one, so Plyterm is).
    Away,
}

impl Looking {
    /// `focused`: this window has the keyboard; `on_tab`: the notice's
    /// pane is one of the tab this window shows, on screen or not
    /// (behind a zoom, a collapsed stack member, a hidden float).
    pub fn of(focused: bool, on_tab: bool) -> Self {
        match (focused, on_tab) {
            (true, true) => Looking::AtItsTab,
            (true, false) => Looking::Elsewhere,
            (false, _) => Looking::Away,
        }
    }
}

/// Where a notice goes. The macOS banner proved unreliable (allowed, and
/// still nothing showed), so a window in front draws the notice itself
/// and asks nothing of macOS. A notice about the tab the user is looking
/// at says nothing they can't see: nothing. plyd already holds back what
/// a focused window has on screen, but only pane by pane (a pane behind
/// a zoom counts as unseen), and its idea of focus and of the tab can be
/// a moment behind the window's (a tab switch crossing the notice on the
/// wire); the window is the last word on what it shows.
pub fn deliver(looking: Looking, cfg: &ply_config::Notify) -> Delivery {
    if !cfg.enabled || looking == Looking::AtItsTab {
        return Delivery::Nothing;
    }
    let focused = looking == Looking::Elsewhere;
    let toasts = cfg.toast != ply_config::ToastMode::Off;
    match (focused, toasts, cfg.desktop) {
        (true, true, _) => Delivery::Toast,
        (true, false, true) | (false, false, true) => Delivery::Desktop,
        (false, true, true) => Delivery::DesktopAndQueue,
        (false, true, false) => Delivery::Queue,
        (_, false, false) => Delivery::Nothing,
    }
}

/// A macOS banner's three lines, the same for `osascript` and for
/// Plyterm's own banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    pub title: String,
    pub subtitle: String,
    pub body: String,
}

/// What a macOS banner shows of `t`: the place is the subtitle under the
/// program's words, or the body when there are none (a banner with no
/// body shows its title twice).
pub fn banner(t: &Text) -> Banner {
    if t.body.is_empty() {
        Banner {
            title: t.title.clone(),
            subtitle: String::new(),
            body: t.place.clone(),
        }
    } else {
        Banner {
            title: t.title.clone(),
            subtitle: t.place.clone(),
            body: t.body.clone(),
        }
    }
}

/// Plyterm's own banners (macOS): the permission they need, and the
/// notices waiting for it. Elsewhere there is no such center, and none of
/// this is built.
#[cfg(any(target_os = "macos", test))]
pub use banners::*;

#[cfg(any(target_os = "macos", test))]
mod banners {
    use super::*;
    use ply_protocol::PaneId;

    /// How old the permission answer may get before it is read again.
    pub(super) const SETTINGS_EVERY: Duration = Duration::from_secs(60);
    /// How long notices wait for the permission prompt to be answered;
    /// after that they go the old way until it is.
    pub(super) const PENDING_MAX: Duration = Duration::from_secs(60);

    const ID_PREFIX: &str = "ply.pane.";

    /// The identifier of a pane's banner: one per pane, so a newer notice
    /// from it replaces the banner of the older instead of stacking.
    pub fn request_id(pane: PaneId) -> String {
        format!("{ID_PREFIX}{}", pane.0)
    }

    /// The pane a banner's identifier names (the one a click goes to).
    pub fn pane_of(id: &str) -> Option<PaneId> {
        id.strip_prefix(ID_PREFIX)?.parse().ok().map(PaneId)
    }

    /// One notice on its way to Plyterm's banner.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Request {
        pub id: String,
        pub text: Text,
        pub sound: bool,
    }

    /// What this process knows of Plyterm's notification permission.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Auth {
        /// Not asked yet.
        Unknown,
        /// Asked at `since`; no answer yet.
        Pending {
            since: Instant,
        },
        /// The answer, as of `read`.
        Granted {
            read: Instant,
        },
        Denied {
            read: Instant,
        },
    }

    /// Where a notice goes.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Route {
        /// Plyterm's own banner.
        Native,
        /// `osascript`.
        Fallback,
        /// Ask for permission, and hold the notice for the answer.
        Ask,
        /// Hold the notice: the answer is on its way.
        Hold,
    }

    /// Where a notice goes: `bundled` says Plyterm's banners can be
    /// posted at all (in Plyterm.app, and the framework gave a center).
    pub fn route(bundled: bool, auth: Auth, now: Instant) -> Route {
        if !bundled {
            return Route::Fallback;
        }
        match auth {
            Auth::Unknown => Route::Ask,
            Auth::Pending { since } if now.duration_since(since) < PENDING_MAX => Route::Hold,
            // Nobody answered the prompt: the old way meanwhile.
            Auth::Pending { .. } => Route::Fallback,
            Auth::Granted { .. } => Route::Native,
            Auth::Denied { .. } => Route::Fallback,
        }
    }

    /// Is the answer old enough to read again (a switch in System
    /// Settings since)?
    pub fn stale(auth: Auth, now: Instant) -> bool {
        match auth {
            Auth::Granted { read } | Auth::Denied { read } => {
                now.duration_since(read) >= SETTINGS_EVERY
            }
            Auth::Unknown | Auth::Pending { .. } => false,
        }
    }

    /// What Plyterm's notification center says back, on a thread of its
    /// own; the window hands each to `Notifier::event` on its own thread.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoticeEvent {
        /// Permission, asked for or read again: `None` when it is
        /// undecided (never asked, or reset).
        Authorized(Option<bool>),
        /// The center refused to post this one.
        Failed(Request),
        /// A banner was clicked: the pane it came from.
        Clicked(PaneId),
    }

    /// Where the center sends its `NoticeEvent`s.
    #[cfg(target_os = "macos")]
    pub type Sink = Arc<dyn Fn(NoticeEvent) + Send + Sync>;

    /// Plyterm's notification center. Every call returns at once; the
    /// answers come back as `NoticeEvent`s.
    pub trait Native {
        /// Ask for permission (alert and sound); `NoticeEvent::Authorized`.
        fn ask(&self);
        /// Read the permission again; `NoticeEvent::Authorized`.
        fn read_settings(&self);
        /// Post `r`, replacing its pane's banner; `NoticeEvent::Failed`
        /// when refused.
        fn post(&self, r: &Request);
    }

    /// Plyterm's banners in one window: the center, what is known of the
    /// permission, and what waits for it.
    pub struct Banners {
        center: Box<dyn Native>,
        pub(super) auth: Auth,
        /// A settings read is on its way: don't start another.
        reading: bool,
        /// Notices waiting for the permission answer, one per pane.
        pub(super) held: Vec<Request>,
    }

    impl Banners {
        pub fn new(center: Box<dyn Native>) -> Self {
            Self {
                center,
                auth: Auth::Unknown,
                reading: false,
                held: Vec::new(),
            }
        }

        /// Would a notice now go the old way?
        pub(super) fn falls_back(&self, now: Instant) -> bool {
            route(true, self.auth, now) == Route::Fallback
        }

        /// Send `r` on: Plyterm's banner, held for the permission answer,
        /// or `fallback`.
        pub(super) fn notify(&mut self, r: Request, fallback: &Fallback, now: Instant) {
            match route(true, self.auth, now) {
                Route::Native => {
                    self.center.post(&r);
                    self.read_again(now);
                }
                Route::Fallback => {
                    // The prompt went unanswered: what waited goes too.
                    if matches!(self.auth, Auth::Pending { .. }) {
                        for h in std::mem::take(&mut self.held) {
                            fallback.show(&h.text, h.sound);
                        }
                    }
                    fallback.show(&r.text, r.sound);
                    self.read_again(now);
                }
                Route::Ask => {
                    self.hold(r);
                    self.auth = Auth::Pending { since: now };
                    self.center.ask();
                }
                Route::Hold => self.hold(r),
            }
        }

        /// What the center said back. Returns the pane to bring to the
        /// front when a banner was clicked.
        pub(super) fn event(
            &mut self,
            ev: NoticeEvent,
            fallback: &Fallback,
            now: Instant,
        ) -> Option<PaneId> {
            match ev {
                NoticeEvent::Authorized(answer) => {
                    self.reading = false;
                    self.auth = match answer {
                        Some(true) => Auth::Granted { read: now },
                        Some(false) => Auth::Denied { read: now },
                        None => Auth::Unknown,
                    };
                    tracing::debug!(?answer, "desktop notices: Plyterm's permission");
                    for h in std::mem::take(&mut self.held) {
                        if answer == Some(true) {
                            self.center.post(&h);
                        } else {
                            fallback.show(&h.text, h.sound);
                        }
                    }
                    None
                }
                NoticeEvent::Failed(r) => {
                    fallback.show(&r.text, r.sound);
                    // Refused after a yes: the yes is no longer news; ask
                    // again with the next one (no prompt if it was decided).
                    if matches!(self.auth, Auth::Granted { .. }) {
                        self.auth = Auth::Unknown;
                    }
                    None
                }
                NoticeEvent::Clicked(pane) => Some(pane),
            }
        }

        /// Hold `r` for the permission answer, in place of an older one
        /// from its pane; never more than a minute's worth.
        fn hold(&mut self, r: Request) {
            self.held.retain(|h| h.id != r.id);
            if self.held.len() >= MAX_PER_MINUTE {
                self.held.remove(0);
            }
            self.held.push(r);
        }

        /// Read the permission again when the answer is old, one read at
        /// a time.
        fn read_again(&mut self, now: Instant) {
            if self.reading || !stale(self.auth, now) {
                return;
            }
            self.reading = true;
            self.center.read_settings();
        }
    }
}

/// The program and arguments that show `t` on `platform`, `None` where
/// there is nothing to show it with.
pub fn command(platform: Platform, t: &Text, sound: bool) -> Option<Vec<String>> {
    match platform {
        Platform::MacOs => {
            let mut show = "display notification (item 1 of argv) with title (item 2 of argv) \
                            subtitle (item 3 of argv)"
                .to_string();
            if sound {
                show.push_str(" sound name \"Glass\"");
            }
            let mut args: Vec<String> = ["-e", "on run argv", "-e", &show, "-e", "end run", "--"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            let b = banner(t);
            args.extend([b.body, b.title, b.subtitle]);
            Some(args)
        }
        Platform::NotifySend => {
            let body = if t.body.is_empty() {
                t.place.clone()
            } else {
                format!("{}\n{}", t.body, t.place)
            };
            let mut args = vec!["--app-name=Ply".to_string()];
            if sound {
                args.push("--hint=string:sound-name:complete".into());
            }
            args.extend(["--".to_string(), t.title.clone(), body]);
            Some(args)
        }
        Platform::None => None,
    }
}

/// The old way: `osascript` on macOS, `notify-send` on Linux.
pub struct Fallback {
    platform: Platform,
    program: Option<String>,
    runner: Box<dyn Runner>,
}

impl Fallback {
    /// The program and arguments that show `t`, when there is one.
    fn run_args(&self, t: &Text, sound: bool) -> Option<(&str, Vec<String>)> {
        Some((self.program.as_deref()?, command(self.platform, t, sound)?))
    }

    fn can(&self, t: &Text, sound: bool) -> bool {
        self.run_args(t, sound).is_some()
    }

    fn show(&self, t: &Text, sound: bool) {
        if let Some((program, args)) = self.run_args(t, sound) {
            self.runner.run(program, &args);
        }
    }
}

/// One window's notifier.
pub struct Notifier {
    fallback: Fallback,
    sent: VecDeque<Instant>,
    /// Plyterm's own banners, when this process can post them (macOS,
    /// in Plyterm.app).
    #[cfg(any(target_os = "macos", test))]
    native: Option<Banners>,
}

impl Notifier {
    /// The platform's notifier, run for real.
    pub fn system() -> Self {
        let (platform, program) = Platform::here();
        Self {
            fallback: Fallback {
                platform,
                program,
                runner: Box::new(SystemRunner {
                    in_flight: Arc::new(AtomicUsize::new(0)),
                    timeout: RUN_TIMEOUT,
                }),
            },
            sent: VecDeque::new(),
            #[cfg(any(target_os = "macos", test))]
            native: None,
        }
    }

    /// Post as Plyterm from now on, when this process is Plyterm.app and
    /// the framework gives a center; `sink` takes what it says back.
    /// Otherwise nothing changes: notices go by `osascript`.
    #[cfg(target_os = "macos")]
    pub fn with_plyterm_banners(mut self, sink: Sink) -> Self {
        self.native = crate::notify_macos::Center::new(sink).map(|c| Banners::new(Box::new(c)));
        self
    }

    #[cfg(test)]
    pub fn with(platform: Platform, program: &str, runner: Box<dyn Runner>) -> Self {
        Self {
            fallback: Fallback {
                platform,
                program: Some(program.into()),
                runner,
            },
            sent: VecDeque::new(),
            native: None,
        }
    }

    /// Could a notice go up now at all?
    fn can_show(&self, t: &Text, sound: bool, _now: Instant) -> bool {
        #[cfg(any(target_os = "macos", test))]
        if self.native.as_ref().is_some_and(|b| !b.falls_back(_now)) {
            return true;
        }
        self.fallback.can(t, sound)
    }

    /// Show `n`, unless `[notify]` says not to or too many went up in the
    /// last minute. Returns whether it was handed on (to a notifier, or
    /// held for the permission answer).
    pub fn notify(&mut self, n: &Notice, cfg: &ply_config::Notify, now: Instant) -> bool {
        if !cfg.enabled || !cfg.desktop {
            return false;
        }
        let t = text(n);
        if !self.can_show(&t, cfg.sound, now) {
            return false;
        }
        while self
            .sent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
        {
            self.sent.pop_front();
        }
        if self.sent.len() >= MAX_PER_MINUTE {
            tracing::debug!("desktop notice dropped: {MAX_PER_MINUTE} this minute already");
            return false;
        }
        self.sent.push_back(now);
        #[cfg(any(target_os = "macos", test))]
        if let Some(b) = &mut self.native {
            let r = Request {
                id: request_id(n.pane),
                text: t,
                sound: cfg.sound,
            };
            b.notify(r, &self.fallback, now);
            return true;
        }
        self.fallback.show(&t, cfg.sound);
        true
    }

    /// What Plyterm's notification center said back. Returns the pane to
    /// bring to the front when a banner was clicked.
    #[cfg(any(target_os = "macos", test))]
    pub fn event(&mut self, ev: NoticeEvent, now: Instant) -> Option<ply_protocol::PaneId> {
        match &mut self.native {
            Some(b) => b.event(ev, &self.fallback, now),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ply_protocol::PaneId;
    use std::sync::Mutex;

    fn done(exit: i32, secs: u64, cmd: &str) -> Notice {
        Notice {
            session: "work".into(),
            tab: 1,
            tab_name: "2".into(),
            pane: PaneId(4),
            pane_index: 1,
            pane_name: String::new(),
            kind: NoticeKind::Done {
                exit: Some(exit),
                secs,
                cmd: cmd.into(),
            },
        }
    }

    /// A run: the program and its arguments.
    type Run = (String, Vec<String>);

    #[derive(Default, Clone)]
    struct Record(Arc<Mutex<Vec<Run>>>);

    impl Runner for Record {
        fn run(&self, program: &str, args: &[String]) {
            self.0.lock().unwrap().push((program.into(), args.to_vec()));
        }
    }

    /// `(title, place, body)` of `kind`, in tab 2 named `tab_name`.
    fn says(kind: NoticeKind, tab_name: &str) -> (String, String, String) {
        let mut n = done(0, 0, "");
        n.kind = kind;
        n.tab_name = tab_name.into();
        let t = text(&n);
        (t.title, t.place, t.body)
    }

    fn strs(t: &(String, String, String)) -> (&str, &str, &str) {
        (t.0.as_str(), t.1.as_str(), t.2.as_str())
    }

    /// Every kind leads with the tab: its name, or "Tab 2" as the tab
    /// bar shows an unnamed one (which the daemon names by number).
    #[test]
    fn a_notice_leads_with_the_tab_and_says_what_happened() {
        let kinds = |exit| {
            [
                NoticeKind::Done {
                    exit,
                    secs: 192,
                    cmd: "cargo test".into(),
                },
                NoticeKind::Quiet {
                    process: "claude".into(),
                    secs: 252,
                },
                NoticeKind::Attention {
                    title: "Claude Code".into(),
                    body: "Claude is waiting for your input".into(),
                },
            ]
        };
        let named: Vec<_> = kinds(Some(0))
            .into_iter()
            .map(|k| says(k, "signals"))
            .collect();
        assert_eq!(
            named.iter().map(strs).collect::<Vec<_>>(),
            [
                (
                    "signals finished",
                    "work · signals · pane 1",
                    "cargo test · ran 3m 12s"
                ),
                (
                    "signals went quiet",
                    "work · signals · pane 1",
                    "claude · ran 4m 12s"
                ),
                (
                    "signals wants attention",
                    "work · signals · pane 1",
                    "Claude Code: Claude is waiting for your input"
                ),
            ]
        );
        for unnamed in ["2", ""] {
            let said: Vec<_> = kinds(Some(2))
                .into_iter()
                .map(|k| says(k, unnamed))
                .collect();
            assert_eq!(
                said.iter().map(strs).collect::<Vec<_>>(),
                [
                    (
                        "Tab 2 failed (exit 2)",
                        "work · tab 2 · pane 1",
                        "cargo test · ran 3m 12s"
                    ),
                    (
                        "Tab 2 went quiet",
                        "work · tab 2 · pane 1",
                        "claude · ran 4m 12s"
                    ),
                    (
                        "Tab 2 wants attention",
                        "work · tab 2 · pane 1",
                        "Claude Code: Claude is waiting for your input"
                    ),
                ],
                "tab_name {unnamed:?}"
            );
        }
    }

    /// What's missing is left out, never shown as a blank.
    #[test]
    fn a_notice_with_little_to_say() {
        // No status from the shell is a finish; no command line, the time.
        let t = says(
            NoticeKind::Done {
                exit: None,
                secs: 42,
                cmd: " ".into(),
            },
            "build",
        );
        assert_eq!(
            strs(&t),
            ("build finished", "work · build · pane 1", "ran 42s")
        );
        let t = says(
            NoticeKind::Quiet {
                process: String::new(),
                secs: 12,
            },
            "",
        );
        assert_eq!(
            (t.0.as_str(), t.2.as_str()),
            ("Tab 2 went quiet", "ran 12s")
        );
        let attention = |title: &str, body: &str| {
            says(
                NoticeKind::Attention {
                    title: title.into(),
                    body: body.into(),
                },
                "build",
            )
            .2
        };
        assert_eq!(attention("", ""), "bell");
        assert_eq!(attention("Claude Code", ""), "Claude Code");
        assert_eq!(attention("", "done"), "done");
        // A long command line is cut; a named pane says its name.
        let mut n = done(0, 3700, &"x".repeat(100));
        n.tab_name = "build".into();
        n.pane_name = "server".into();
        let t = text(&n);
        assert_eq!(t.title, "build finished");
        assert_eq!(t.place, "work · build · server");
        assert_eq!(t.body, format!("{}… · ran 1h 1m", "x".repeat(59)));
        // The window's toast wraps its body over four lines: the same
        // command line is whole there, and only a far longer one is cut.
        assert_eq!(
            toast_text(&n).body,
            format!("{} · ran 1h 1m", "x".repeat(100))
        );
        let mut huge = done(0, 3700, &"y".repeat(500));
        huge.tab_name = "build".into();
        assert_eq!(
            toast_text(&huge).body,
            format!("{}… · ran 1h 1m", "y".repeat(TOAST_CMD_MAX - 1))
        );
        // Everything but the command line is the same as the banner's.
        let (a, b) = (text(&huge), toast_text(&huge));
        assert_eq!((a.title, a.place), (b.title, b.place));
    }

    /// The text rides as arguments to a fixed script: quotes, backslashes
    /// and a leading dash in what a program printed stay text.
    #[test]
    fn the_macos_command_never_puts_text_in_the_script() {
        let mut n = done(1, 12, r#"-rf "x"\ & do shell script "rm""#);
        n.session = "a\"b".into();
        let t = text(&n);
        let args = command(Platform::MacOs, &t, false).unwrap();
        assert_eq!(
            &args[..7],
            &[
                "-e",
                "on run argv",
                "-e",
                "display notification (item 1 of argv) with title (item 2 of argv) subtitle (item 3 of argv)",
                "-e",
                "end run",
                "--",
            ]
        );
        assert_eq!(args[7], r#"-rf "x"\ & do shell script "rm" · ran 12s"#);
        assert_eq!(args[8], t.title);
        assert_eq!(args[9], "a\"b · tab 2 · pane 1");
        assert_eq!(args.len(), 10);
        let bare = Text {
            body: String::new(),
            ..t.clone()
        };
        let args = command(Platform::MacOs, &bare, false).unwrap();
        assert_eq!(
            (args[7].as_str(), args[9].as_str()),
            ("a\"b · tab 2 · pane 1", ""),
            "no body: the place is the body"
        );
        let with_sound = command(Platform::MacOs, &t, true).unwrap();
        assert!(with_sound[3].ends_with(" sound name \"Glass\""));
    }

    #[test]
    fn the_linux_command_is_notify_send_with_the_text_after_dashes() {
        let mut n = done(0, 12, "make");
        n.kind = NoticeKind::Attention {
            title: "Claude Code".into(),
            body: "--help me".into(),
        };
        let args = command(Platform::NotifySend, &text(&n), false).unwrap();
        assert_eq!(
            args,
            vec![
                "--app-name=Ply".to_string(),
                "--".into(),
                "Tab 2 wants attention".into(),
                "Claude Code: --help me\nwork · tab 2 · pane 1".into(),
            ]
        );
        let args = command(Platform::NotifySend, &text(&n), true).unwrap();
        assert_eq!(args[1], "--hint=string:sound-name:complete");
        assert_eq!(command(Platform::None, &text(&n), false), None);
    }

    /// In front: the toast alone. Behind: the banner, and the toast
    /// waiting for the window to come back. Each switch turns off only
    /// its own half; `enabled = false` turns off both.
    #[test]
    fn which_way_a_notice_is_shown() {
        use Looking::{Away, Elsewhere};
        use ply_config::{Notify, ToastMode};
        let on = Notify::default();
        assert_eq!(deliver(Elsewhere, &on), Delivery::Toast);
        assert_eq!(deliver(Away, &on), Delivery::DesktopAndQueue);
        let timed = Notify {
            toast: ToastMode::Seconds(8),
            ..on.clone()
        };
        assert_eq!(deliver(Elsewhere, &timed), Delivery::Toast);
        assert_eq!(deliver(Away, &timed), Delivery::DesktopAndQueue);
        let no_toast = Notify {
            toast: ToastMode::Off,
            ..on.clone()
        };
        assert_eq!(deliver(Elsewhere, &no_toast), Delivery::Desktop);
        assert_eq!(deliver(Away, &no_toast), Delivery::Desktop);
        let no_desktop = Notify {
            desktop: false,
            ..on.clone()
        };
        assert_eq!(deliver(Elsewhere, &no_desktop), Delivery::Toast);
        assert_eq!(deliver(Away, &no_desktop), Delivery::Queue);
        let neither = Notify {
            desktop: false,
            toast: ToastMode::Off,
            ..on.clone()
        };
        assert_eq!(deliver(Elsewhere, &neither), Delivery::Nothing);
        assert_eq!(deliver(Away, &neither), Delivery::Nothing);
        let off = Notify {
            enabled: false,
            ..on
        };
        assert_eq!(deliver(Elsewhere, &off), Delivery::Nothing);
        assert_eq!(deliver(Away, &off), Delivery::Nothing);
    }

    /// The user reported toasts about the very tab they were on. With
    /// the window in front, a notice about a pane of the tab it shows —
    /// on screen or behind a zoom, a stack, a hidden float — is neither a
    /// toast nor a banner, whatever `[notify]` says. In the background
    /// the tab shown doesn't matter: the user isn't looking at it.
    #[test]
    fn nothing_about_the_tab_the_user_is_on() {
        use ply_config::{Notify, ToastMode};
        assert_eq!(Looking::of(true, true), Looking::AtItsTab);
        assert_eq!(Looking::of(true, false), Looking::Elsewhere);
        assert_eq!(Looking::of(false, true), Looking::Away);
        assert_eq!(Looking::of(false, false), Looking::Away);
        let on = Notify::default();
        for cfg in [
            on.clone(),
            Notify {
                toast: ToastMode::Seconds(8),
                ..on.clone()
            },
            Notify {
                toast: ToastMode::Off,
                ..on.clone()
            },
            Notify {
                desktop: false,
                ..on.clone()
            },
        ] {
            assert_eq!(
                deliver(Looking::of(true, true), &cfg),
                Delivery::Nothing,
                "{cfg:?}"
            );
        }
        assert_eq!(
            deliver(Looking::of(false, true), &on),
            Delivery::DesktopAndQueue,
            "in the background: the banner, and a toast that waits (and is \
             dropped on return if the window is still on its tab)"
        );
    }

    #[test]
    fn config_and_the_rate_limit_decide_what_runs() {
        let rec = Record::default();
        let mut nf = Notifier::with(Platform::MacOs, "/usr/bin/osascript", Box::new(rec.clone()));
        let cfg = ply_config::Notify::default();
        let t0 = Instant::now();
        let off = ply_config::Notify {
            enabled: false,
            ..cfg.clone()
        };
        assert!(!nf.notify(&done(0, 30, "a"), &off, t0));
        let quiet = ply_config::Notify {
            desktop: false,
            ..cfg.clone()
        };
        assert!(!nf.notify(&done(0, 30, "a"), &quiet, t0));
        assert!(rec.0.lock().unwrap().is_empty());
        for i in 0..MAX_PER_MINUTE {
            assert!(nf.notify(&done(0, 30, "a"), &cfg, t0 + Duration::from_secs(i as u64)));
        }
        assert!(
            !nf.notify(&done(0, 30, "a"), &cfg, t0 + Duration::from_secs(30)),
            "a flood is cut"
        );
        assert!(
            nf.notify(&done(0, 30, "a"), &cfg, t0 + Duration::from_secs(61)),
            "and recovers"
        );
        let runs = rec.0.lock().unwrap();
        assert_eq!(runs.len(), MAX_PER_MINUTE + 1);
        assert_eq!(runs[0].0, "/usr/bin/osascript");
    }

    /// Where there is no notifier, nothing is tried and nothing fails.
    #[test]
    fn no_notifier_is_quiet() {
        let rec = Record::default();
        let mut nf = Notifier::with(Platform::None, "", Box::new(rec.clone()));
        nf.fallback.program = None;
        assert!(!nf.notify(
            &done(0, 30, "a"),
            &ply_config::Notify::default(),
            Instant::now()
        ));
        assert!(rec.0.lock().unwrap().is_empty());
    }

    /// What the fake native center was asked to do.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Call {
        Ask,
        Read,
        Post(Request),
    }

    #[derive(Default, Clone)]
    struct FakeCenter(Arc<Mutex<Vec<Call>>>);

    impl Native for FakeCenter {
        fn ask(&self) {
            self.0.lock().unwrap().push(Call::Ask);
        }
        fn read_settings(&self) {
            self.0.lock().unwrap().push(Call::Read);
        }
        fn post(&self, r: &Request) {
            self.0.lock().unwrap().push(Call::Post(r.clone()));
        }
    }

    impl FakeCenter {
        fn take(&self) -> Vec<Call> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    impl Record {
        fn take(&self) -> Vec<Run> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    /// A notifier in Plyterm.app (the fake center) with `osascript` behind.
    fn bundled() -> (Notifier, FakeCenter, Record) {
        let (center, rec) = (FakeCenter::default(), Record::default());
        let mut nf = Notifier::with(Platform::MacOs, "/usr/bin/osascript", Box::new(rec.clone()));
        nf.native = Some(Banners::new(Box::new(center.clone())));
        (nf, center, rec)
    }

    impl Notifier {
        fn banners(&mut self) -> &mut Banners {
            self.native.as_mut().expect("bundled")
        }
    }

    fn on(n: &mut Notice, pane: u64) -> &Notice {
        n.pane = PaneId(pane);
        n
    }

    fn posted(pane: u64) -> impl Fn(&Call) -> bool {
        move |c| matches!(c, Call::Post(r) if r.id == request_id(PaneId(pane)))
    }

    #[test]
    fn which_way_a_notice_goes() {
        let t0 = Instant::now();
        let later = t0 + PENDING_MAX;
        let all = [
            Auth::Unknown,
            Auth::Pending { since: t0 },
            Auth::Granted { read: t0 },
            Auth::Denied { read: t0 },
        ];
        for auth in all {
            assert_eq!(
                route(false, auth, t0),
                Route::Fallback,
                "no bundle: {auth:?}"
            );
        }
        assert_eq!(route(true, Auth::Unknown, t0), Route::Ask);
        assert_eq!(route(true, Auth::Pending { since: t0 }, t0), Route::Hold);
        assert_eq!(
            route(true, Auth::Pending { since: t0 }, later),
            Route::Fallback,
            "an unanswered prompt stops holding"
        );
        assert_eq!(route(true, Auth::Granted { read: t0 }, t0), Route::Native);
        assert_eq!(route(true, Auth::Denied { read: t0 }, t0), Route::Fallback);
        // Read again once a minute, not before; nothing to read while
        // undecided.
        let minute = t0 + SETTINGS_EVERY;
        assert!(!stale(
            Auth::Granted { read: t0 },
            minute - Duration::from_secs(1)
        ));
        assert!(stale(Auth::Granted { read: t0 }, minute));
        assert!(stale(Auth::Denied { read: t0 }, minute));
        assert!(!stale(Auth::Unknown, minute));
        assert!(!stale(Auth::Pending { since: t0 }, minute));
    }

    #[test]
    fn one_banner_per_pane() {
        assert_eq!(request_id(PaneId(4)), "ply.pane.4");
        assert_eq!(request_id(PaneId(4)), request_id(PaneId(4)));
        assert_ne!(request_id(PaneId(4)), request_id(PaneId(40)));
        assert_eq!(pane_of(&request_id(PaneId(1234))), Some(PaneId(1234)));
        assert_eq!(pane_of("ply.pane."), None);
        assert_eq!(pane_of("ply.pane.x"), None);
        assert_eq!(pane_of("com.apple.something.4"), None);
    }

    /// Plyterm's banner says what the osascript one said, line for line.
    #[test]
    fn the_native_banner_has_the_osascript_text() {
        let mut n = done(1, 12, "cargo test");
        let mut attention = n.clone();
        attention.kind = NoticeKind::Attention {
            title: "Claude Code".into(),
            body: "Claude is waiting for your input".into(),
        };
        for (n, sound) in [(&mut n, false), (&mut attention, true)] {
            let t = text(n);
            let args = command(Platform::MacOs, &t, sound).unwrap();
            let (mut nf, center, _) = bundled();
            nf.banners().auth = Auth::Granted {
                read: Instant::now(),
            };
            let cfg = ply_config::Notify {
                sound,
                ..Default::default()
            };
            assert!(nf.notify(n, &cfg, Instant::now()));
            let [Call::Post(r)] = &center.take()[..] else {
                panic!("one post");
            };
            assert_eq!(r.sound, sound);
            assert_eq!(r.id, request_id(n.pane));
            let b = banner(&r.text);
            // osascript: item 1 body, item 2 title, item 3 subtitle.
            assert_eq!(
                [&b.body, &b.title, &b.subtitle],
                [&args[7], &args[8], &args[9]]
            );
        }
        let b = banner(&text(&attention));
        assert_eq!(b.subtitle, "work · tab 2 · pane 1");
        let b = banner(&text(&n));
        assert_eq!(
            (b.body.as_str(), b.subtitle.as_str()),
            ("cargo test · ran 12s", "work · tab 2 · pane 1")
        );
    }

    /// Not in an app bundle: osascript, as before, and nothing is asked.
    #[test]
    fn unbundled_goes_by_osascript() {
        let rec = Record::default();
        let mut nf = Notifier::with(Platform::MacOs, "/usr/bin/osascript", Box::new(rec.clone()));
        let cfg = ply_config::Notify::default();
        assert!(nf.notify(&done(0, 30, "a"), &cfg, Instant::now()));
        let runs = rec.take();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].0, "/usr/bin/osascript");
        assert!(nf.native.is_none());
        assert_eq!(
            nf.event(NoticeEvent::Clicked(PaneId(1)), Instant::now()),
            None
        );
    }

    /// The first notice asks and waits; a yes posts what waited, natively,
    /// and what comes after; the answer is read again after a minute.
    #[test]
    fn granted_goes_native_after_asking_once() {
        let (mut nf, center, rec) = bundled();
        let cfg = ply_config::Notify::default();
        let t0 = Instant::now();
        let mut n = done(0, 30, "a");
        assert!(nf.notify(on(&mut n, 1), &cfg, t0));
        assert_eq!(center.take(), vec![Call::Ask], "asked, nothing posted yet");
        // Pending: held, not asked again. A newer one from pane 1
        // replaces its older.
        assert!(nf.notify(on(&mut n, 2), &cfg, t0));
        n.kind = NoticeKind::Done {
            exit: Some(1),
            secs: 31,
            cmd: "b".into(),
        };
        assert!(nf.notify(on(&mut n, 1), &cfg, t0));
        assert!(center.take().is_empty());
        assert_eq!(nf.banners().held.len(), 2);
        assert_eq!(
            nf.event(
                NoticeEvent::Authorized(Some(true)),
                t0 + Duration::from_secs(2)
            ),
            None
        );
        let calls = center.take();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls.iter().any(posted(2)));
        let Some(Call::Post(r)) = calls.iter().find(|c| posted(1)(c)) else {
            panic!("pane 1 posted");
        };
        assert!(
            r.text.title.contains("failed"),
            "the newer one: {}",
            r.text.title
        );
        assert!(nf.banners().held.is_empty());
        let t1 = t0 + Duration::from_secs(10);
        assert!(nf.notify(on(&mut n, 3), &cfg, t1));
        assert!(matches!(&center.take()[..], [Call::Post(_)]), "no read yet");
        // A minute on: post on the old answer, and read it once.
        let t2 = t0 + Duration::from_secs(70);
        assert!(nf.notify(on(&mut n, 3), &cfg, t2));
        assert!(nf.notify(on(&mut n, 4), &cfg, t2));
        let calls = center.take();
        assert_eq!(
            calls.iter().filter(|c| **c == Call::Read).count(),
            1,
            "{calls:?}"
        );
        assert_eq!(calls.len(), 3);
        assert!(rec.take().is_empty(), "osascript never ran");
        // Switched off in System Settings since: osascript from now on.
        nf.event(NoticeEvent::Authorized(Some(false)), t2);
        assert!(nf.notify(on(&mut n, 5), &cfg, t2 + Duration::from_secs(1)));
        assert!(center.take().is_empty());
        assert_eq!(rec.take().len(), 1);
    }

    /// A no sends what waited, and what comes after, by osascript; a
    /// later yes in System Settings is picked up on the next read.
    #[test]
    fn denied_goes_by_osascript_until_granted() {
        let (mut nf, center, rec) = bundled();
        let cfg = ply_config::Notify::default();
        let t0 = Instant::now();
        let mut n = done(0, 30, "a");
        assert!(nf.notify(on(&mut n, 1), &cfg, t0));
        assert_eq!(center.take(), vec![Call::Ask]);
        assert!(rec.take().is_empty(), "held, not sent");
        nf.event(NoticeEvent::Authorized(Some(false)), t0);
        assert_eq!(rec.take().len(), 1, "the held one");
        assert!(nf.notify(on(&mut n, 2), &cfg, t0 + Duration::from_secs(5)));
        assert_eq!(rec.take().len(), 1);
        assert!(center.take().is_empty(), "not asked again");
        let t1 = t0 + Duration::from_secs(61);
        assert!(nf.notify(on(&mut n, 2), &cfg, t1));
        assert_eq!(rec.take().len(), 1);
        assert_eq!(center.take(), vec![Call::Read]);
        nf.event(NoticeEvent::Authorized(Some(true)), t1);
        assert!(nf.notify(on(&mut n, 2), &cfg, t1 + Duration::from_secs(1)));
        assert!(matches!(&center.take()[..], [Call::Post(_)]));
        assert!(rec.take().is_empty());
    }

    /// Nobody answers the prompt: after `PENDING_MAX` what waited, and
    /// what comes, goes by osascript; a late yes still takes.
    #[test]
    fn an_unanswered_prompt_does_not_hold_forever() {
        let (mut nf, center, rec) = bundled();
        let cfg = ply_config::Notify::default();
        let t0 = Instant::now();
        let mut n = done(0, 30, "a");
        assert!(nf.notify(on(&mut n, 1), &cfg, t0));
        assert_eq!(center.take(), vec![Call::Ask]);
        assert!(nf.notify(on(&mut n, 2), &cfg, t0 + PENDING_MAX));
        assert_eq!(rec.take().len(), 2, "the held one and the new one");
        assert!(center.take().is_empty(), "not asked twice");
        nf.event(NoticeEvent::Authorized(Some(true)), t0 + PENDING_MAX);
        assert!(nf.notify(on(&mut n, 3), &cfg, t0 + PENDING_MAX));
        assert!(matches!(&center.take()[..], [Call::Post(_)]));
    }

    /// A banner the center refused goes by osascript, and the next notice
    /// asks again; a click names its pane.
    #[test]
    fn a_refused_banner_falls_back_and_a_click_names_the_pane() {
        let (mut nf, center, rec) = bundled();
        let cfg = ply_config::Notify::default();
        let t0 = Instant::now();
        nf.banners().auth = Auth::Granted { read: t0 };
        let n = done(0, 30, "a");
        assert!(nf.notify(&n, &cfg, t0));
        let [Call::Post(r)] = &center.take()[..] else {
            panic!("posted");
        };
        assert_eq!(nf.event(NoticeEvent::Failed(r.clone()), t0), None);
        let runs = rec.take();
        assert_eq!(runs.len(), 1);
        assert_eq!(
            runs[0].1,
            command(Platform::MacOs, &r.text, r.sound).unwrap()
        );
        assert_eq!(nf.banners().auth, Auth::Unknown);
        assert!(nf.notify(&n, &cfg, t0));
        assert_eq!(center.take(), vec![Call::Ask]);
        assert_eq!(
            nf.event(NoticeEvent::Clicked(PaneId(4)), t0),
            Some(PaneId(4))
        );
    }

    /// The real runner with a program that isn't there, and ones that
    /// hang: none blocks the caller, at most `MAX_IN_FLIGHT` run, and the
    /// hung ones are killed at the timeout (and reaped: none outlives the
    /// test).
    #[test]
    fn the_system_runner_never_blocks() {
        let r = SystemRunner {
            in_flight: Arc::new(AtomicUsize::new(0)),
            timeout: Duration::from_millis(300),
        };
        let t0 = Instant::now();
        r.run("/nonexistent/notifier", &[]);
        r.run("/bin/sleep", &["30".into()]);
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert_eq!(r.in_flight.load(Ordering::Acquire), 1);
        r.run("/bin/sleep", &["30".into()]);
        r.run("/bin/sleep", &["30".into()]);
        assert_eq!(r.in_flight.load(Ordering::Acquire), MAX_IN_FLIGHT, "capped");
        while r.in_flight.load(Ordering::Acquire) > 0 {
            assert!(t0.elapsed() < Duration::from_secs(5), "never killed");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
