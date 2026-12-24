//! Reactor rules, each proven against `FakePlatform`.

use std::time::{Duration, Instant};

use tatami_config::{Config, Outer, Rule};
use tatami_protocol::{IpcEvent, Layout, Rect, Response, Size, WindowHandle};
use tatami_state::{SavedMonitor, SavedNode, SavedState, SavedWindow, SavedWorkspace};

use super::{Outcome, OverviewItem, Reactor};
use crate::fake::{Behaviour, FakeCall, FakePlatform};
use crate::parking::is_parked;
use crate::platform::{
    KeyDisposition, Mods, MonitorInfo, Platform, PlatformEvent, RawKeyEvent, SetOrder, Shape,
};
use crate::tree::{Leaf, NodeKind};
use crate::window::WindowKind;

const W: f64 = 1000.0;
const H: f64 = 800.0;

fn mon(uuid: &str, x: f64) -> MonitorInfo {
    MonitorInfo {
        uuid: uuid.into(),
        name: format!("Display {uuid}"),
        frame: Rect::new(x, 0.0, W, H),
        visible: Rect::new(x, 0.0, W, H),
        is_main: x == 0.0,
        builtin: false,
    }
}

/// A laptop's own panel.
fn laptop(uuid: &str, x: f64) -> MonitorInfo {
    MonitorInfo {
        builtin: true,
        ..mon(uuid, x)
    }
}

fn cfg() -> Config {
    let mut c = Config::default();
    c.gaps.inner = 0;
    c.gaps.outer = Outer::all(0);
    // Most tests exercise i3-style tiling within one workspace; the
    // shipped defaults (dwm's master and stack) have tests of their own.
    c.layout.default = Layout::HTiles;
    c.workspaces.new_window = tatami_config::NewWindow::Tile;
    // Today's behaviour unless a test asks for one window each.
    c.workspaces.one_window_each = tatami_config::OneWindowEach::Never;
    c
}

/// The shipped `one_window_each = "laptop"`.
fn cfg_laptop() -> Config {
    let mut c = cfg();
    c.workspaces.one_window_each = tatami_config::OneWindowEach::Laptop;
    c
}

fn cfg_own() -> Config {
    let mut c = cfg();
    c.workspaces.new_window = tatami_config::NewWindow::OwnWorkspace;
    c
}

fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect::new(x, y, w, h)
}

/// A window to create before the reactor starts.
struct Win {
    bundle: &'static str,
    title: &'static str,
    frame: Rect,
}

fn win(bundle: &'static str, title: &'static str, x: f64) -> Win {
    Win {
        bundle,
        title,
        frame: r(x, 100.0, 300.0, 300.0),
    }
}

struct T {
    r: Reactor<FakePlatform>,
    now: Instant,
    out: Vec<Outcome>,
}

/// Fake with `wins` (one app per distinct bundle id), before the reactor.
fn fake_with(mons: Vec<MonitorInfo>, wins: &[Win]) -> (FakePlatform, Vec<WindowHandle>) {
    let f = FakePlatform::new(mons);
    let mut pids: Vec<(&str, i32)> = Vec::new();
    let mut hs = Vec::new();
    for w in wins {
        let pid = match pids.iter().find(|p| p.0 == w.bundle) {
            Some(p) => p.1,
            None => {
                let pid = f.add_app(w.bundle, &w.bundle.replace("com.", ""));
                pids.push((w.bundle, pid));
                pid
            }
        };
        hs.push(f.add_window(pid, w.title, w.frame));
    }
    f.take_events();
    (f, hs)
}

/// Start and settle, keeping the platform call log.
fn start_logged(f: FakePlatform, c: Config, saved: Option<SavedState>) -> T {
    let now = Instant::now();
    f.set_now(now);
    let mut t = T {
        r: Reactor::new(f, c, saved, now),
        now,
        out: Vec::new(),
    };
    t.settle();
    t
}

fn start(f: FakePlatform, c: Config, saved: Option<SavedState>) -> T {
    let mut t = start_logged(f, c, saved);
    t.calls();
    t
}

fn setup(mons: Vec<MonitorInfo>, wins: &[Win]) -> (T, Vec<WindowHandle>) {
    let (f, hs) = fake_with(mons, wins);
    (start(f, cfg(), None), hs)
}

impl T {
    fn fake(&mut self) -> &mut FakePlatform {
        self.r.platform()
    }

    /// The fake's clock follows the test's (`Behaviour::size_after`).
    fn tick(&mut self) {
        let now = self.now;
        self.fake().set_now(now);
    }

    fn pump(&mut self) {
        self.tick();
        for _ in 0..50 {
            let evs = self.fake().take_events();
            if evs.is_empty() {
                return;
            }
            for e in evs {
                let o = self.r.on_platform_event(e, self.now);
                self.out.extend(o);
            }
        }
        panic!("events never settle");
    }

    /// Deliver events and run frame-verify timers (anything due within a
    /// second) until none is pending. Restore deadlines are left alone.
    fn settle(&mut self) {
        self.pump();
        for _ in 0..20 {
            match self.r.next_due() {
                Some(d) if d <= self.now + Duration::from_secs(1) => {
                    self.now = self.now.max(d);
                    self.tick();
                    let o = self.r.on_timer(self.now);
                    self.out.extend(o);
                    self.pump();
                }
                _ => return,
            }
        }
        panic!("timers never settle");
    }

    /// Let `d` pass and run what came due.
    fn elapse(&mut self, d: Duration) {
        self.now += d;
        self.tick();
        let o = self.r.on_timer(self.now);
        self.out.extend(o);
        self.pump();
    }

    /// Change the screens and wait out the settle, as a dock would.
    fn replug(&mut self, screens: Vec<MonitorInfo>) {
        self.fake().set_screens(screens);
        self.pump();
        self.elapse(super::SCREENS_SETTLE);
        self.settle();
    }

    fn event(&mut self, e: PlatformEvent) {
        let o = self.r.on_platform_event(e, self.now);
        self.out.extend(o);
        self.settle();
    }

    fn run(&mut self, cmd: &str) -> Response {
        let args: Vec<String> = cmd.split_whitespace().map(String::from).collect();
        let (resp, o) = self.r.handle_request(&args, self.now);
        self.out.extend(o);
        self.settle();
        resp
    }

    fn ok(&mut self, cmd: &str) {
        let resp = self.run(cmd);
        assert!(resp.ok, "{cmd}: {}", resp.error);
    }

    fn frame(&mut self, h: WindowHandle) -> Rect {
        self.fake().frame(h).expect("window exists")
    }

    fn calls(&mut self) -> Vec<FakeCall> {
        self.fake().take_calls()
    }

    fn focused(&self) -> Option<WindowHandle> {
        self.r.focused.map(|id| self.r.wins[id].w.handle)
    }

    fn focus(&mut self, h: WindowHandle) {
        self.event(PlatformEvent::WindowFocused(h));
    }

    fn key(&mut self, raw: RawKeyEvent) -> KeyDisposition {
        self.r.on_key(raw, self.now)
    }

    /// Run queued key actions; no timers, so the which-key clock stays put.
    fn drain(&mut self) {
        let o = self.r.drain(self.now);
        self.out.extend(o);
        self.pump();
    }

    fn mon_id(&self, uuid: &str) -> crate::MonitorId {
        *self
            .r
            .order
            .iter()
            .find(|&&m| self.r.monitors[m].info.uuid == uuid)
            .unwrap()
    }

    fn visible_name(&self, uuid: &str) -> String {
        let m = self.mon_id(uuid);
        let ws = self.r.model.visible_on(m).unwrap();
        self.r.model.name_of(ws).unwrap().to_string()
    }

    /// Window titles of the focused monitor's workspace in tree order.
    fn order(&self) -> Vec<String> {
        let ws = self.r.model.visible_on(self.r.focused_monitor).unwrap();
        self.r
            .tree
            .leaves(self.r.workspaces[ws].root)
            .into_iter()
            .map(|l| match self.r.tree.window_of(l) {
                Some(id) => self.r.wins[id].w.title.clone(),
                None => "?".into(),
            })
            .collect()
    }

    fn broadcasts(&mut self) -> Vec<IpcEvent> {
        std::mem::take(&mut self.out)
            .into_iter()
            .filter_map(|o| match o {
                Outcome::Broadcast(e) => Some(e),
                _ => None,
            })
            .collect()
    }
}

fn alt() -> Mods {
    Mods {
        alt: true,
        ..Mods::default()
    }
}

fn down(keycode: u16, mods: Mods) -> RawKeyEvent {
    RawKeyEvent::Down {
        keycode,
        mods,
        repeat: false,
    }
}

const K_H: u16 = 0x04;
const K_X: u16 = 0x07;
const K_W: u16 = 0x0D;
const K_R: u16 = 0x0F;
const K_3: u16 = 0x14;
const K_N: u16 = 0x2D;
const K_C: u16 = 0x08;

fn set_frames(calls: &[FakeCall], h: WindowHandle) -> Vec<SetOrder> {
    calls
        .iter()
        .filter_map(|c| match c {
            FakeCall::SetFrame { window, order, .. } if *window == h => Some(*order),
            _ => None,
        })
        .collect()
}

// ---- adoption and new windows ----------------------------------------------

#[test]
fn adoption_tiles_two_windows_side_by_side_on_each_monitor() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 400.0),
            win("com.c", "c", 1100.0),
            win("com.d", "d", 1500.0),
        ],
    );
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[1]), r(500.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[2]), r(W, 0.0, 500.0, H));
    assert_eq!(t.frame(h[3]), r(1500.0, 0.0, 500.0, H));
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(
        t.visible_name("m2"),
        "2",
        "one workspace each, no two called the same"
    );
}

#[test]
fn adoption_unparks_a_stray_parked_window() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[Win {
            bundle: "com.a",
            title: "a",
            frame: r(999.0, 799.0, 400.0, 300.0),
        }],
    );
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
}

#[test]
fn new_window_goes_after_the_focused_one_and_takes_focus() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.a", "b", 300.0),
            win("com.a", "c", 600.0),
        ],
    );
    t.focus(h[0]);
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let n = t.fake().add_window(pid, "new", r(10.0, 10.0, 100.0, 100.0));
    t.settle();
    assert_eq!(t.order(), ["a", "new", "b", "c"]);
    assert_eq!(t.frame(n), r(250.0, 0.0, 250.0, H));
    assert_eq!(t.frame(h[2]), r(750.0, 0.0, 250.0, H));
    assert_eq!(t.focused(), Some(n));
}

#[test]
fn in_a_master_layout_a_new_window_becomes_the_master() {
    // dwm's attach, the shipped default: the newcomer takes the master
    // area and the old master heads the stack. `attach = "stack"` keeps
    // the master and puts the newcomer atop the stack.
    let run = |attach: tatami_config::Attach| {
        let (f, h) = fake_with(
            vec![mon("m1", 0.0)],
            &[win("com.a", "a", 0.0), win("com.a", "b", 300.0)],
        );
        let mut c = Config::default();
        c.gaps.inner = 0;
        c.gaps.outer = Outer::all(0);
        c.layout.attach = attach;
        // Tiled into the visible workspace (each program in its own
        // workspace, the default, would give it one of its own).
        c.workspaces.new_window = tatami_config::NewWindow::Tile;
        let mut t = start(f, c, None);
        assert_eq!(t.frame(h[0]), r(0.0, 0.0, 550.0, H), "a is the master");
        t.focus(h[0]);
        let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
        let n = t.fake().add_window(pid, "new", r(10.0, 10.0, 100.0, 100.0));
        t.settle();
        assert_eq!(t.focused(), Some(n));
        (t.order(), t.frame(n), t.frame(h[0]))
    };
    let (order, new, a) = run(tatami_config::Attach::Master);
    assert_eq!(order, ["new", "a", "b"]);
    assert_eq!(new, r(0.0, 0.0, 550.0, H));
    assert_eq!(a, r(550.0, 0.0, 450.0, 400.0));
    let (order, new, a) = run(tatami_config::Attach::Stack);
    assert_eq!(order, ["a", "new", "b"]);
    assert_eq!(a, r(0.0, 0.0, 550.0, H));
    assert_eq!(new, r(550.0, 0.0, 450.0, 400.0));
}

#[test]
fn a_new_window_is_tiled_whatever_its_app_says_about_its_size() {
    // A relaunched app answers Accessibility with errors for a moment, so
    // its new window said it was not resizable. Taken at its word it
    // floated for good and no key would tile or move it. What an app
    // says about its size is not a reason to float: a minimum is learned
    // from the writes instead.
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let n = t.fake().add_window_with(
        pid,
        "new",
        r(10.0, 10.0, 100.0, 100.0),
        Shape {
            resizable: false,
            ..Shape::document()
        },
    );
    t.settle();
    let id = t.r.by_handle[&n];
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Tiled);
    assert_eq!(t.frame(n).w, 500.0);
    assert_eq!(t.frame(h[0]).w, 500.0);
    t.ok("move left");
    assert_eq!(t.frame(n).x, 0.0, "and the keys move it");
}

#[test]
fn a_window_whose_app_errors_on_frame_writes_stays_a_tile_and_lands_later() {
    // The first write and the retry half a second later both fail;
    // `settle` runs that retry. The window is a tile all along, its slot
    // reserved; the third write, two seconds on, puts it there.
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let n = t.fake().add_window(pid, "new", r(10.0, 10.0, 100.0, 100.0));
    t.fake().set_behaviour(
        n,
        Behaviour {
            error_writes: 2,
            ..Behaviour::default()
        },
    );
    t.settle();
    let id = t.r.by_handle[&n];
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Tiled);
    assert_eq!(t.frame(h[0]).w, 500.0, "a's slot already makes room");
    assert_eq!(t.frame(n).w, 100.0, "the app has not taken the frame yet");
    t.elapse(Duration::from_secs(2));
    t.settle();
    assert_eq!(t.frame(n), r(500.0, 0.0, 500.0, H));
    assert_eq!(t.r.wins[id].w.stubborn, None, "an error teaches no minimum");
}

#[test]
fn a_new_window_that_ignores_writes_is_held_to_its_size_then_asked_again() {
    // An app that ignored writes while launching kept its launch size as
    // a minimum for the daemon's life; a young window that did not move
    // at all is held to it for half a minute and then asked again.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            Win {
                bundle: "com.b",
                title: "b",
                frame: r(300.0, 0.0, 700.0, H),
            },
        ],
    );
    f.set_behaviour(
        h[1],
        Behaviour {
            ignore_frames: true,
            ..Behaviour::default()
        },
    );
    let mut t = start_logged(f, cfg(), None);
    let id = t.r.by_handle[&h[1]];
    assert_eq!(t.frame(h[1]).w, 700.0);
    assert_eq!(
        t.frame(h[0]),
        r(0.0, 0.0, 300.0, H),
        "a makes room meanwhile"
    );
    assert!(t.r.wins[id].learned.until.is_some(), "held, not proven");
    t.fake().set_behaviour(h[1], Behaviour::default());
    t.elapse(Duration::from_secs(31));
    t.settle();
    assert_eq!(t.frame(h[1]), r(500.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
}

#[test]
fn a_minimum_the_window_resized_to_is_kept_and_never_asked_below_again() {
    // Podman at home: asked for 616, it went to 640. A minimum learned
    // like that is the app's; forgotten every half minute, the layout
    // asked 616 again, the window refused, and the neighbours moved back
    // and forth for good.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    f.set_behaviour(
        h[1],
        Behaviour {
            min_size: Some(Size { w: 700.0, h: 0.0 }),
            ..Behaviour::default()
        },
    );
    let mut t = start_logged(f, cfg(), None);
    assert_eq!(t.frame(h[1]), r(300.0, 0.0, 700.0, H));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 300.0, H));
    t.calls();
    for _ in 0..10 {
        t.elapse(Duration::from_secs(31));
        t.settle();
    }
    assert!(
        !t.calls()
            .iter()
            .any(|c| matches!(c, FakeCall::SetFrame { .. })),
        "nothing is asked again"
    );
    // Seen narrower than its minimum (its app lifted it, or the user
    // dragged it): the minimum is forgotten.
    t.fake().set_behaviour(h[1], Behaviour::default());
    t.fake().user_set_frame(h[1], r(300.0, 0.0, 600.0, H));
    t.settle();
    let id = t.r.by_handle[&h[1]];
    assert_eq!(t.r.wins[id].w.stubborn, None);
}

#[test]
fn a_declared_minimum_is_planned_for_from_the_first_write_and_kept() {
    // X11's size hints: the platform says the minimum up front and holds
    // the window to it. Learned instead, the neighbour was covered until
    // the late verify, and again for a moment every half minute.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    f.set_behaviour(
        h[1],
        Behaviour {
            min_size: Some(Size { w: 700.0, h: 0.0 }),
            declares_min: true,
            ..Behaviour::default()
        },
    );
    let mut t = start_logged(f, cfg(), None);
    let widths: Vec<f64> = t
        .calls()
        .iter()
        .filter_map(|c| match c {
            FakeCall::SetFrame { window, rect, .. } if *window == h[1] => Some(rect.w),
            _ => None,
        })
        .collect();
    assert_eq!(widths, vec![700.0], "never asked below its minimum");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 300.0, H));
    assert_eq!(t.frame(h[1]), r(300.0, 0.0, 700.0, H));
    t.elapse(Duration::from_secs(31));
    t.settle();
    let writes = t
        .calls()
        .iter()
        .filter(|c| matches!(c, FakeCall::SetFrame { .. }))
        .count();
    assert_eq!(writes, 0, "a declared minimum is not asked again");
}

#[test]
fn new_window_lands_on_the_monitor_under_its_centre() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0)],
    );
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let n = t
        .fake()
        .add_window(pid, "right", r(1200.0, 100.0, 300.0, 300.0));
    t.settle();
    assert_eq!(t.frame(n), r(W, 0.0, W, H));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
}

#[test]
fn focus_event_before_window_created_is_applied_on_arrival() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.a", "b", 1200.0)],
    );
    t.focus(h[1]);
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    // AX order: focus first, then creation. The new window is on m1 while
    // m2 is focused, so only the early focus event can make it focused.
    let next = WindowHandle(h[1].0 + 1);
    t.event(PlatformEvent::WindowFocused(next));
    let n = t
        .fake()
        .add_window(pid, "late", r(100.0, 100.0, 300.0, 300.0));
    assert_eq!(n, next);
    t.settle();
    assert_eq!(t.focused(), Some(n));
}

#[test]
fn rules_float_ignore_and_workspace() {
    let mut c = cfg();
    c.rules = vec![
        Rule {
            app_id: Some("com.float".into()),
            float: true,
            ..Rule::default()
        },
        Rule {
            title_regex: Some("^picture".into()),
            ignore: true,
            ..Rule::default()
        },
        Rule {
            app_name_regex: Some("MAIL".into()),
            workspace: Some("3".into()),
            ..Rule::default()
        },
    ];
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.float", "f", 200.0),
            win("com.a", "Picture in picture", 400.0),
            win("com.mail", "inbox", 600.0),
        ],
    );
    let mut t = start(f, c, None);
    assert_eq!(
        t.frame(h[1]),
        r(200.0, 100.0, 300.0, 300.0),
        "floating left alone"
    );
    assert!(!t.r.by_handle.contains_key(&h[2]), "ignored");
    // No workspace is called 3: the mail window was open at start, and a
    // rule makes its workspace only for a window that appears (see
    // `a_rule_makes_its_workspace_only_for_a_window_that_appears`), so
    // it stays where it opened.
    assert!(t.r.model.find("3").is_none());
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[3]), r(500.0, 0.0, 500.0, H), "mail tiles here");
}

/// The owner's Chrome: every window of the app goes to the workspace he
/// named `web`, on whichever monitor it lives, without taking him there.
#[test]
fn an_app_rule_sends_new_windows_to_their_named_workspace_quietly() {
    let mut c = cfg();
    c.rules = vec![
        Rule {
            app_id: Some("com.google.Chrome".into()),
            workspace: Some("web".into()),
            ..Rule::default()
        },
        Rule {
            app_id: Some("com.slack".into()),
            workspace: Some("chat".into()),
            ..Rule::default()
        },
    ];
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.term", "shell", 0.0), win("com.mail", "inbox", W)],
    );
    let mut t = start(f, c, None);
    // `web` made by hand on the right monitor, which then goes back to 2.
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.ok("workspace-new web");
    t.ok("workspace 2");
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.out.clear();
    let web = t.r.model.find("web").unwrap();
    let m2 = t.mon_id("m2");
    // Chrome opens a window on the left monitor.
    let page = t.open("com.google.Chrome", "page", 100.0);
    assert_eq!(t.ws_of(page), web, "into web");
    assert!(
        is_parked(&t.frame(page), &[r(0.0, 0.0, W, H), r(W, 0.0, W, H)]),
        "parked with web, out of sight: {:?}",
        t.frame(page)
    );
    assert_eq!(t.focused(), Some(h[0]), "quiet: focus stays");
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.visible_name("m2"), "2");
    assert!(
        !t.broadcasts()
            .iter()
            .any(|e| matches!(e, IpcEvent::WorkspaceChanged { .. })),
        "nothing was switched"
    );
    assert_eq!(
        t.frame(h[0]),
        r(0.0, 0.0, W, H),
        "the shell keeps the screen"
    );
    // A second window goes the same way; web shows them together.
    let docs = t.open("com.google.Chrome", "docs", 300.0);
    assert_eq!(t.ws_of(docs), web);
    t.ok("workspace web");
    assert_eq!(
        t.r.model.visible_on(m2),
        Some(web),
        "shown on its own monitor"
    );
    assert_eq!(t.tiles_in(web), [page, docs]);
    assert_eq!(t.frame(page), r(W, 0.0, 500.0, H));
    // No workspace called chat (1.13): Slack's window makes it, on the
    // monitor it opened on, kept, as quietly.
    t.ok("workspace 1");
    t.focus(h[0]);
    t.out.clear();
    let m1 = t.mon_id("m1");
    let slack = t.open("com.slack", "general", 100.0);
    let chat = t.r.model.find("chat").expect("made by the rule");
    assert_eq!(t.ws_of(slack), chat);
    assert_eq!(t.r.ws_monitor(chat), m1, "where it opened");
    assert!(t.r.model.is_kept(chat), "kept, as one made by hand");
    assert_eq!(t.focused(), Some(h[0]), "quiet: focus stays");
    assert_eq!(t.visible_name("m1"), "1");
    assert!(
        !t.broadcasts()
            .iter()
            .any(|e| matches!(e, IpcEvent::WorkspaceChanged { .. })),
        "nothing was switched"
    );
    // Slack's next window goes there too, and chat outlives the app.
    let dm = t.open("com.slack", "dm", 100.0);
    assert_eq!(t.ws_of(dm), chat);
    t.fake().remove_window(slack);
    t.fake().remove_window(dm);
    t.settle();
    assert_eq!(t.r.model.find("chat"), Some(chat));
}

#[test]
fn a_rule_makes_its_workspace_only_for_a_window_that_appears() {
    // A window there at start (or found by a scan) is not "a window of
    // the app appearing": it stays where it is, and nothing is made.
    let mut c = cfg();
    c.rules = vec![Rule {
        app_id: Some("com.slack".into()),
        workspace: Some("chat".into()),
        ..Rule::default()
    }];
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.slack", "general", 0.0)]);
    let t = start(f, c, None);
    assert!(t.r.model.find("chat").is_none());
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.r.model.name_of(t.ws_of(h[0])), Some("1"));
    // A bad name in a rule makes nothing, and the window stays in front.
    let mut c = cfg();
    c.rules = vec![Rule {
        app_id: Some("com.slack".into()),
        workspace: Some("next".into()),
        ..Rule::default()
    }];
    let (f, _) = fake_with(vec![mon("m1", 0.0)], &[]);
    let mut t = start(f, c, None);
    let w = t.open("com.slack", "dm", 0.0);
    assert_eq!(t.r.model.name_of(t.ws_of(w)), Some("1"));
}

#[test]
fn a_follow_rule_shows_its_workspace_and_without_follow_you_stay() {
    let mut c = cfg();
    c.rules = vec![
        Rule {
            app: Some("chrome".into()),
            workspace: Some("web".into()),
            follow: true,
            ..Rule::default()
        },
        Rule {
            app: Some("slack".into()),
            workspace: Some("chat".into()),
            ..Rule::default()
        },
    ];
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.term", "shell", 0.0)],
    );
    let mut t = start(f, c, None);
    t.focus(h[0]);
    // Without follow: made, filled, and you stay where you are.
    let slack = open_app(&mut t, "com.tinyspeck.slackmacgap", "Slack", "general");
    assert_eq!(ws_name_of(&t, slack), "chat");
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.focused(), Some(h[0]));
    // With follow: the workspace is shown and the new window focused.
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    let web = t.r.model.find("web").expect("made by the rule");
    assert_eq!(t.ws_of(page), web);
    assert_eq!(t.visible_name("m1"), "web");
    assert_eq!(t.focused(), Some(page));
    assert_eq!(t.frame(page), r(0.0, 0.0, W, H), "laid out, in sight");
    // Moved to the other monitor and hidden there, it is followed there.
    t.ok("move-workspace-to-monitor right");
    assert_eq!(t.r.ws_monitor(web), t.mon_id("m2"));
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.ok("workspace 2");
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    assert_eq!(t.visible_name("m2"), "2");
    let docs = open_app(&mut t, "com.google.Chrome", "Google Chrome", "docs");
    assert_eq!(t.ws_of(docs), web);
    assert_eq!(t.visible_name("m2"), "web");
    assert_eq!(t.focused(), Some(docs));
}

#[test]
fn app_workspaces_place_apps_by_plain_name_on_kept_workspaces() {
    // The owner: "zoom goes on a zoom workspace, chrome on chrome, ermine
    // on ermine, and then I can move them to monitors".
    let (f, h) = fake_with(vec![laptop("lap", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut c = cfg_laptop();
    c.workspaces.app_workspaces = vec!["zoom".into(), "chrome".into(), "ermine".into()];
    c.rules = vec![Rule {
        app: Some("ermine".into()),
        workspace: Some("notes".into()),
        ..Rule::default()
    }];
    let mut t = start(f, c, None);
    assert!(t.r.one_each_on, "the lone laptop spreads new windows");
    t.focus(h[0]);
    let call = open_app(&mut t, "us.zoom.xos", "zoom.us", "Meeting");
    let zoom = t.r.model.find("zoom").expect("the first window makes it");
    assert_eq!(t.ws_of(call), zoom);
    assert!(t.r.model.is_kept(zoom), "kept, as one made by hand");
    assert_eq!(t.focused(), Some(h[0]), "quiet, as any rule");
    // Its next window tiles in beside it, not on a zoom-2.
    let chat = open_app(&mut t, "us.zoom.xos", "zoom.us", "Chat");
    assert_eq!(t.tiles_in(zoom), [call, chat]);
    assert!(t.r.model.find("zoom-2").is_none());
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    assert_eq!(ws_name_of(&t, page), "chrome");
    // A [[rules]] entry for the same app wins over the list.
    let note = open_app(&mut t, "dev.ermine", "Ermine", "n");
    assert_eq!(ws_name_of(&t, note), "notes");
    assert!(t.r.model.find("ermine").is_none());
    // The laptop's spread never splits it.
    t.ok("workspace zoom");
    t.ok("spread-workspaces");
    assert_eq!(t.tiles_in(zoom), [call, chat], "kept workspaces stay whole");
    // A window of an app on no list still gets one of its own.
    let x = open_app(&mut t, "com.x", "X", "x");
    assert_eq!(ws_name_of(&t, x), "x");
}

#[test]
fn ctrl_p_on_the_overview_writes_a_rule_for_the_window_s_app() {
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg(), None);
    t.focus(h[0]);
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    let rules = |t: &mut T| -> Vec<tatami_config::rules::RuleSpec> {
        std::mem::take(&mut t.out)
            .into_iter()
            .filter_map(|o| match o {
                Outcome::Rule(s) => Some(s),
                _ => None,
            })
            .collect()
    };
    const K_P: u16 = 35;
    // On workspace 1: chrome goes to 1.
    t.ok("overview");
    let id = t.r.by_handle[&page];
    select(&mut t, OverviewItem::Window(id));
    t.out.clear();
    assert_eq!(t.key(down(K_P, ctrl())), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(
        rules(&mut t),
        [tatami_config::rules::RuleSpec {
            app: "chrome".into(),
            workspace: Some("1".into()),
            follow: false
        }]
    );
    assert!(t.r.overview, "the list stays open");
    assert!(t.r.flash.as_ref().is_some_and(|f| f.0.contains("chrome")));
    // On a workspace called chrome: the plain list entry.
    t.key(down(53, Mods::default()));
    t.focus(page);
    t.ok("move-node-to-workspace --create --focus-follows-window chrome");
    t.ok("overview");
    select(&mut t, OverviewItem::Window(id));
    t.out.clear();
    t.key(down(K_P, ctrl()));
    t.drain();
    assert_eq!(
        rules(&mut t),
        [tatami_config::rules::RuleSpec {
            app: "chrome".into(),
            workspace: None,
            follow: false
        }]
    );
    // On a workspace line, not a window: said, nothing written.
    let ws = t.ws_of(page);
    select(&mut t, OverviewItem::Workspace(ws));
    t.key(down(K_P, ctrl()));
    t.drain();
    assert!(rules(&mut t).is_empty());
    // A plain p is still a window's letter, and the `?` list names ctrl+p.
    assert!(
        tatami_help::tables::overview_rows()
            .iter()
            .any(|(k, d)| k == "ctrl+p" && d.contains("always open"))
    );
}

// ---- frame transactions ------------------------------------------------------

#[test]
fn window_ignoring_frames_goes_stubborn_after_three_attempts() {
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 10.0)]);
    f.set_behaviour(
        h[0],
        Behaviour {
            ignore_frames: true,
            ..Behaviour::default()
        },
    );
    let mut t = start_logged(f, cfg(), None);
    let calls = t.calls();
    assert_eq!(
        &set_frames(&calls, h[0])[..3],
        [
            SetOrder::PosSizePos,
            SetOrder::PosSizePos,
            SetOrder::PosSizePos
        ]
    );
    let id = t.r.by_handle[&h[0]];
    // Smaller than asked in both: where it stopped, for that size asked.
    let c = t.r.wins[id].w.ceiling;
    assert_eq!(c.short, Size { w: 300.0, h: 300.0 });
    assert_eq!(c.short_of, Size { w: W, h: H });
    assert_eq!(t.r.wins[id].w.max(), None, "one stop is no maximum");
    assert!(!t.r.tx_pending(), "no transaction left running");
    t.ok("balance-sizes");
    assert!(
        set_frames(&t.calls(), h[0]).len() <= 1,
        "a stubborn window gets at most one untracked request"
    );
    assert!(!t.r.tx_pending());
}

#[test]
fn min_size_window_retries_then_its_slot_grows_to_fit() {
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    f.set_behaviour(
        h[1],
        Behaviour {
            min_size: Some(Size { w: 700.0, h: 0.0 }),
            ..Behaviour::default()
        },
    );
    let mut t = start_logged(f, cfg(), None);
    let calls = t.calls();
    assert!(set_frames(&calls, h[1]).contains(&SetOrder::PosSizePos));
    // b keeps its 700 and a shrinks to what is left: side by side, no
    // overlap.
    assert_eq!(t.frame(h[1]), r(300.0, 0.0, 700.0, H));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 300.0, H));
    let id = t.r.by_handle[&h[1]];
    assert_eq!(t.r.wins[id].w.stubborn, Some(Size { w: 700.0, h: 0.0 }));
    assert!(!t.r.tx_pending());
}

#[test]
fn dragging_a_tiled_window_snaps_it_back() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.fake().user_set_frame(h[0], r(50.0, 60.0, 200.0, 200.0));
    t.settle();
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
}

#[test]
fn our_own_echo_causes_no_second_request() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[0]);
    t.calls();
    t.ok("layout v_tiles");
    let calls = t.calls();
    assert_eq!(set_frames(&calls, h[0]), [SetOrder::PosSizePos]);
    assert_eq!(set_frames(&calls, h[1]), [SetOrder::PosSizePos]);
}

// ---- minimize / destroy ------------------------------------------------------

#[test]
fn minimize_removes_from_tree_and_deminimize_reinserts() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.fake().set_minimized(h[0], true).unwrap();
    t.settle();
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H));
    assert!(t.r.wins[t.r.by_handle[&h[0]]].w.minimized);
    t.fake().set_minimized(h[0], false).unwrap();
    t.settle();
    assert_eq!(t.order().len(), 2);
    assert_eq!(t.frame(h[1]).w, 500.0);
    assert_eq!(t.frame(h[0]).w, 500.0);
}

#[test]
fn destroying_the_focused_window_focuses_its_neighbour_and_relays() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.a", "b", 300.0),
            win("com.a", "c", 600.0),
        ],
    );
    t.focus(h[1]);
    t.ok("close");
    assert_eq!(t.order(), ["a", "c"]);
    assert_eq!(t.focused(), Some(h[2]));
    assert_eq!(t.frame(h[2]), r(500.0, 0.0, 500.0, H));
    assert!(t.out.contains(&Outcome::Dirty));
}

#[test]
fn app_termination_drops_all_its_windows() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a1", 0.0),
            win("com.a", "a2", 300.0),
            win("com.b", "b", 600.0),
        ],
    );
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    t.event(PlatformEvent::AppTerminated(pid));
    assert_eq!(t.order(), ["b"]);
    assert_eq!(t.frame(h[2]), r(0.0, 0.0, W, H));
    assert!(t.calls().contains(&FakeCall::Unobserve(pid)));
}

// ---- workspaces ------------------------------------------------------------

#[test]
fn switching_parks_on_the_free_corner_and_returning_unparks() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[0]);
    t.ok("workspace-new web");
    // m2 is to the right, so m1 parks bottom-left: 1pt left on screen.
    assert_eq!(t.frame(h[0]), r(1.0 - 500.0, H - 1.0, 500.0, H));
    assert_eq!(t.frame(h[1]), r(1.0 - 500.0, H - 1.0, 500.0, H));
    assert_eq!(t.focused(), None);
    let ev = t.broadcasts();
    assert!(ev.contains(&IpcEvent::WorkspaceChanged {
        monitor: "m1".into(),
        workspace: "web".into(),
        prev: Some("1".into()),
    }));
    t.ok("workspace 1");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[1]), r(500.0, 0.0, 500.0, H));
    assert_eq!(t.focused(), Some(h[0]));
}

#[test]
fn floating_window_gets_its_frame_back_after_parking() {
    let mut c = cfg();
    c.rules = vec![Rule {
        app_id: Some("com.f".into()),
        float: true,
        ..Rule::default()
    }];
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.f", "f", 200.0)]);
    let mut t = start(f, c, None);
    t.ok("workspace 2");
    assert!(is_parked(&t.frame(h[0]), &[r(0.0, 0.0, W, H)]));
    t.ok("workspace 1");
    assert_eq!(t.frame(h[0]), r(200.0, 100.0, 300.0, 300.0));
}

/// `list-workspaces --all --json` as `(name, monitor index, visible, kept)`.
fn workspaces(t: &mut T) -> Vec<(String, u64, bool, bool)> {
    let resp = t.run("list-workspaces --all --json");
    assert!(resp.ok, "{}", resp.error);
    resp.data
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap().to_string(),
                r["monitor_index"].as_u64().unwrap(),
                r["visible"] == true,
                r["kept"] == true,
            )
        })
        .collect()
}

fn ws_row(name: &str, monitor: u64, visible: bool, kept: bool) -> (String, u64, bool, bool) {
    (name.to_string(), monitor, visible, kept)
}

#[test]
fn a_fresh_start_has_one_workspace_per_monitor() {
    for n in 1..=3usize {
        let mons: Vec<MonitorInfo> = (0..n)
            .map(|i| mon(&format!("m{}", i + 1), i as f64 * W))
            .collect();
        let (mut t, _) = setup(mons, &[]);
        let want: Vec<_> = (1..=n as u64)
            .map(|i| ws_row(&i.to_string(), i, true, false))
            .collect();
        assert_eq!(workspaces(&mut t), want, "{n} monitor(s): one each, no ten");
    }
}

#[test]
fn switching_by_name_shows_the_workspace_on_its_own_monitor() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.focus(h[1]);
    t.ok("workspace-new web");
    t.ok("workspace 2");
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    // From the left monitor: web is the right monitor's, and shows there.
    t.ok("workspace web");
    assert_eq!(t.visible_name("m1"), "1", "the left keeps its own");
    assert_eq!(t.visible_name("m2"), "web");
    assert_eq!(t.r.focused_monitor, t.mon_id("m2"), "focus went with it");
    let p = t.fake().mouse_location().unwrap();
    assert!(p.x >= W, "and the pointer, for the next chord: {p:?}");
    assert!(is_parked(
        &t.frame(h[1]),
        &[r(0.0, 0.0, W, H), r(W, 0.0, W, H)]
    ));
    // And back by name, from anywhere.
    t.ok("workspace 2");
    assert_eq!(t.frame(h[1]), r(W, 0.0, W, H));
    assert_eq!(t.focused(), Some(h[1]));
}

#[test]
fn a_new_workspace_is_made_on_this_monitor_and_named_on_the_sheet() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0)],
    );
    t.focus(h[0]);
    // alt+shift+n with the pointer on the right monitor.
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    let shift_alt = Mods {
        alt: true,
        shift: true,
        ..Mods::default()
    };
    assert_eq!(t.key(down(K_N, shift_alt)), KeyDisposition::Swallow);
    t.drain();
    let made = t.r.model.visible_on(t.mon_id("m2")).unwrap();
    assert_eq!(t.r.ws_name(made), "3", "the lowest free number for now");
    assert!(t.r.model.is_kept(made), "made by hand: kept");
    let p = t.r.prompt.as_ref().expect("the sheet asks its name");
    assert_eq!(p.title, "Name workspace 3");
    assert_eq!(p.command, ["rename-workspace", "3"]);
    assert_eq!(t.visible_name("m1"), "1", "the other monitor is left alone");
    let plain = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    // A clash is said on the sheet, which stays for another try.
    t.key(plain(18)); // `1`
    t.key(plain(36));
    let p = t.r.prompt.as_ref().expect("still asking");
    assert!(p.hint.contains("already"), "{}", p.hint);
    t.key(plain(51)); // ⌫
    // `my web`: a space is a dash, one word.
    for k in [46, 16, 49, 13, 14, 11] {
        t.key(plain(k));
    }
    assert_eq!(t.r.prompt.as_ref().unwrap().text, "my-web");
    t.key(plain(36));
    t.drain();
    assert!(t.r.prompt.is_none());
    assert_eq!(t.r.ws_name(made), "my-web");
    assert_eq!(t.visible_name("m2"), "my-web");
    assert_eq!(
        workspaces(&mut t),
        [ws_row("1", 1, true, false), ws_row("my-web", 2, true, true)],
        "the right's 2 was empty and made on the way: gone once left"
    );
    // Esc keeps the number it was given (2 is free again).
    t.ok("workspace-new");
    t.key(plain(53));
    t.drain();
    assert!(t.r.prompt.is_none());
    assert!(t.r.model.find("2").is_some_and(|ws| t.r.model.is_kept(ws)));
    assert_eq!(t.visible_name("m2"), "2");
    // From the CLI, a name at once; a taken or bad one is refused.
    t.ok("workspace-new mail");
    assert_eq!(t.visible_name("m2"), "mail");
    assert!(t.r.prompt.is_none(), "named already: nothing asked");
    let resp = t.run("workspace-new mail");
    assert!(!resp.ok && resp.error.contains("already"), "{}", resp.error);
    let resp = t.run("workspace-new next");
    assert!(!resp.ok, "next is a word of `workspace`");
}

#[test]
fn a_workspace_is_renamed_and_kept_and_names_stay_unique() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.out.clear();
    // The one shown here, by one word.
    t.ok("rename-workspace code");
    assert_eq!(t.visible_name("m1"), "code");
    assert!(t.broadcasts().contains(&IpcEvent::WorkspaceChanged {
        monitor: "m1".into(),
        workspace: "code".into(),
        prev: Some("1".into()),
    }));
    // Any by its name, from anywhere.
    t.ok("rename-workspace 2 web");
    assert_eq!(t.visible_name("m2"), "web");
    let resp = t.run("rename-workspace web code");
    assert!(!resp.ok && resp.error.contains("already"), "{}", resp.error);
    let resp = t.run("rename-workspace nope x");
    assert!(!resp.ok && resp.error.contains("no workspace called nope"));
    let resp = t.run("rename-workspace web a;b");
    assert!(!resp.ok, "not a name");
    assert_eq!(
        workspaces(&mut t),
        [ws_row("code", 1, true, true), ws_row("web", 2, true, true)]
    );
    // Its windows went nowhere, and a name survives being left empty.
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    t.ok("workspace-new empty");
    t.ok("rename-workspace empty spare");
    t.ok("workspace code");
    assert!(t.r.model.find("spare").is_some(), "named: kept while empty");
    // `rename-workspace` alone asks on the sheet.
    t.ok("rename-workspace");
    assert_eq!(
        t.r.prompt.as_ref().map(|p| p.command.clone()),
        Some(vec!["rename-workspace".to_string(), "code".to_string()])
    );
}

#[test]
fn deleting_a_workspace_needs_it_empty() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    let resp = t.run("delete-workspace 1");
    assert!(
        !resp.ok && resp.error.contains("has a window"),
        "{}",
        resp.error
    );
    t.ok("workspace-new notes");
    t.ok("workspace-new web");
    // A hidden empty one goes at once.
    t.ok("delete-workspace notes");
    assert!(t.r.model.find("notes").is_none());
    // The one shown: its monitor goes back to what it showed before.
    t.ok("delete-workspace");
    assert!(t.r.model.find("web").is_none());
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    assert_eq!(t.focused(), Some(h[0]));
    // A monitor's only workspace stays, even empty.
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.ok("move-node-to-workspace 1");
    let resp = t.run("delete-workspace 2");
    assert!(
        !resp.ok && resp.error.contains("only workspace"),
        "{}",
        resp.error
    );
    assert_eq!(
        workspaces(&mut t),
        [ws_row("1", 1, true, false), ws_row("2", 2, true, false)]
    );
}

#[test]
fn a_window_moves_to_a_workspace_by_name() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.ok("rename-workspace 2 web");
    t.focus(h[1]);
    // From the CLI (Pluck does this after `focus --window-id`).
    t.ok("move-node-to-workspace web");
    let web = t.r.model.find("web").unwrap();
    assert_eq!(t.ws_of(h[1]), web);
    assert_eq!(t.frame(h[1]), r(W, 0.0, W, H), "on web, shown on m2");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    // On the overview: shift+Enter on a, type `we`, Enter.
    t.focus(h[0]);
    t.ok("overview");
    let a = t.r.by_handle[&h[0]];
    assert_eq!(
        t.r.overview_items[t.r.overview_sel],
        OverviewItem::Window(a)
    );
    let key = |code: u16, shift: bool| RawKeyEvent::Down {
        keycode: code,
        mods: Mods {
            shift,
            ..Mods::default()
        },
        repeat: false,
    };
    assert_eq!(t.key(key(36, true)), KeyDisposition::Swallow);
    assert_eq!(t.r.overview_moving, Some(a));
    let (rows, items) = t.r.overview_rows();
    assert_eq!(items.len(), 2, "every workspace, nothing else: {rows:?}");
    assert!(
        items
            .iter()
            .all(|i| matches!(i, OverviewItem::Workspace(_)))
    );
    for k in [13, 14] {
        t.key(key(k, false)); // w e
    }
    // `we` is a name no workspace has (1.13): making it heads the list,
    // and web, which it is part of, is one ↓ away.
    assert_eq!(
        t.r.overview_items,
        vec![OverviewItem::NewWorkspace, OverviewItem::Workspace(web)]
    );
    assert_eq!(t.r.overview_sel, 0);
    t.key(key(125, false)); // ↓
    assert_eq!(t.key(key(36, false)), KeyDisposition::Swallow);
    assert!(t.r.model.find("we").is_none(), "nothing made");
    assert!(t.r.overview, "the list stays open");
    assert_eq!(t.r.overview_moving, None);
    assert_eq!(t.ws_of(h[0]), web);
    assert_eq!(
        t.r.overview_items[t.r.overview_sel],
        OverviewItem::Window(a),
        "the highlight follows the window to its new place"
    );
    // A name no workspace has: Enter makes it, on the window's monitor.
    t.key(key(36, true));
    for k in [40, 31, 38, 15] {
        t.key(key(k, false)); // k o j r... any word
    }
    let typed = t.r.overview_query.clone().unwrap();
    let (rows, items) = t.r.overview_rows();
    assert_eq!(items, [OverviewItem::NewWorkspace]);
    assert!(
        rows.iter().any(|r| r.desc.contains("new workspace")),
        "{rows:?}"
    );
    t.key(key(36, false));
    let made = t.r.model.find(&typed).expect("made by the move");
    assert_eq!(t.ws_of(h[0]), made);
    assert_eq!(t.r.ws_monitor(made), t.mon_id("m2"));
    assert!(t.r.model.is_kept(made));
}

#[test]
fn shared_model_switch_to_a_workspace_shown_elsewhere_moves_focus_only() {
    let mut c = cfg();
    c.workspaces.model = tatami_config::WorkspaceModel::Shared;
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 1200.0)],
    );
    let mut t = start(f, c, None);
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.visible_name("m2"), "2");
    t.focus(h[0]);
    t.calls();
    t.ok("workspace 2");
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.r.focused_monitor, t.mon_id("m2"));
    assert_eq!(t.focused(), Some(h[1]));
    let calls = t.calls();
    assert!(set_frames(&calls, h[0]).is_empty(), "nothing parked");
}

#[test]
fn summon_workspace_needs_the_shared_model() {
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[]);
    let resp = t.run("summon-workspace 2");
    assert!(!resp.ok && resp.error.contains("shared"));
}

#[test]
fn move_node_creates_the_workspace_and_gc_drops_it_when_left_empty() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[0]);
    let m1 = t.mon_id("m1");
    t.ok("move-node-to-workspace 5");
    let five = t.r.model.find("5").expect("made on the way");
    assert_eq!(t.r.ws_monitor(five), m1);
    assert!(!t.r.model.is_kept(five));
    assert!(is_parked(&t.frame(h[0]), &[r(0.0, 0.0, W, H)]));
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H));
    assert_eq!(
        t.focused(),
        Some(h[1]),
        "focus stays on the source workspace"
    );
    t.ok("workspace 5");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    t.ok("move-node-to-workspace 1 --focus-follows-window");
    assert_eq!(t.visible_name("m1"), "1");
    assert!(t.r.model.find("5").is_none(), "empty 5 collected");
    assert_eq!(t.focused(), Some(h[0]));
}

#[test]
fn back_and_forth_returns_to_the_previous_workspace() {
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    t.ok("workspace 4");
    t.ok("workspace-back-and-forth");
    assert_eq!(t.visible_name("m1"), "1");
}

#[test]
fn focusing_a_parked_window_switches_to_its_workspace() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[0]);
    t.ok("move-node-to-workspace 2");
    t.focus(h[0]);
    assert_eq!(t.visible_name("m1"), "2");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
}

// ---- focus and move -------------------------------------------------------

#[test]
fn focus_moves_by_geometry() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[1]);
    t.ok("focus left");
    assert_eq!(t.focused(), Some(h[0]));
    assert!(t.calls().contains(&FakeCall::Raise(h[0])));
    t.ok("focus right");
    assert_eq!(t.focused(), Some(h[1]));
    assert!(!t.run("focus right").ok, "nothing further right");
}

#[test]
fn focus_crosses_to_the_next_monitor_at_the_edge() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", 1200.0)],
    );
    t.focus(h[0]);
    t.ok("focus right");
    assert_eq!(t.focused(), Some(h[1]));
    assert_eq!(t.r.focused_monitor, t.mon_id("m2"));
}

#[test]
fn focus_wraps_around_within_the_workspace() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.a", "b", 300.0),
            win("com.a", "c", 600.0),
        ],
    );
    t.focus(h[2]);
    t.ok("focus right --wrap-around");
    assert_eq!(t.focused(), Some(h[0]));
}

#[test]
fn focus_back_and_forth_and_dfs() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.a", "b", 300.0),
            win("com.a", "c", 600.0),
        ],
    );
    t.focus(h[0]);
    t.ok("focus dfs-next");
    assert_eq!(t.focused(), Some(h[1]));
    t.ok("focus-back-and-forth");
    assert_eq!(t.focused(), Some(h[0]));
}

#[test]
fn move_at_the_root_edge_goes_to_the_next_monitor() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.a", "b", 400.0),
            win("com.c", "c", 1200.0),
        ],
    );
    t.focus(h[1]);
    t.ok("move right");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    assert_eq!(t.frame(h[2]), r(W, 0.0, 500.0, H));
    assert_eq!(t.frame(h[1]), r(1500.0, 0.0, 500.0, H));
    assert_eq!(t.focused(), Some(h[1]));
    assert_eq!(t.r.focused_monitor, t.mon_id("m2"));
}

#[test]
fn move_inside_the_tree_swaps_neighbours() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.a", "b", 400.0)],
    );
    t.focus(h[0]);
    t.ok("move right");
    assert_eq!(t.order(), ["b", "a"]);
    assert_eq!(t.frame(h[0]), r(500.0, 0.0, 500.0, H));
}

// ---- layout commands ---------------------------------------------------------

#[test]
fn layout_toggles_floating_and_tiling() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[0]);
    t.ok("layout floating tiling");
    let id = t.r.by_handle[&h[0]];
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Floating);
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H));
    t.ok("layout floating tiling");
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Tiled);
    assert_eq!(t.frame(h[1]).w, 500.0);
}

#[test]
fn layout_cycles_to_the_first_argument_that_changes_something() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[0]);
    t.ok("layout tiles horizontal vertical");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, 400.0));
    assert_eq!(t.frame(h[1]), r(0.0, 400.0, W, 400.0));
    t.ok("layout tiles horizontal vertical");
    assert_eq!(t.frame(h[1]), r(500.0, 0.0, 500.0, H));
}

#[test]
fn layout_master_puts_the_first_window_beside_a_stack_of_the_rest() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.a", "b", 300.0),
            win("com.a", "c", 600.0),
        ],
    );
    t.focus(h[0]);
    t.ok("layout master");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 550.0, H));
    assert_eq!(t.frame(h[1]), r(550.0, 0.0, 450.0, 400.0));
    assert_eq!(t.frame(h[2]), r(550.0, 400.0, 450.0, 400.0));
    // The split is the configured default until resized, and a resize
    // from the stack side moves it the other way.
    t.focus(h[2]);
    t.ok("resize width +100");
    assert_eq!(t.frame(h[0]).w, 450.0);
    assert_eq!(t.frame(h[2]), r(450.0, 400.0, 550.0, 400.0));
    // `move left` from the stack makes the window the master.
    t.ok("move left");
    assert_eq!(t.frame(h[2]), r(0.0, 0.0, 450.0, H));
    assert_eq!(t.frame(h[0]), r(450.0, 400.0, 550.0, 400.0));
    // `layout master` again changes nothing; `tiles` goes back.
    assert!(t.run("layout master").ok);
    assert_eq!(t.frame(h[2]), r(0.0, 0.0, 450.0, H));
    t.ok("layout tiles");
    assert_eq!(t.frame(h[2]).h, H);
    assert_eq!(t.frame(h[0]).h, H);
}

#[test]
fn accordion_raises_back_to_front_with_the_focused_window_last() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.a", "b", 300.0),
            win("com.a", "c", 600.0),
        ],
    );
    t.focus(h[0]);
    t.calls();
    t.ok("layout h_accordion");
    let raises: Vec<WindowHandle> = t
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Raise(w) => Some(w),
            _ => None,
        })
        .collect();
    assert_eq!(raises, [h[2], h[1], h[0]]);
    assert_eq!(
        t.focused(),
        Some(h[0]),
        "echoes of the z-order raises ignored"
    );
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 970.0, H));
}

#[test]
fn a_raise_that_never_echoes_does_not_swallow_a_later_focus() {
    // A raise of the window that is already its app's key window echoes
    // nothing on macOS. The echo it was expected to cause must not stay
    // waiting, or the user's own focus of that window, any time later,
    // is taken for it and dropped.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.a", "b", 300.0),
            win("com.a", "c", 600.0),
        ],
    );
    // The platform's own focus is on c, so the accordion's raise of c
    // below echoes nothing.
    t.fake().raise(h[2]).unwrap();
    t.pump();
    t.focus(h[0]);
    t.ok("layout h_accordion");
    assert_eq!(t.focused(), Some(h[0]));
    // A click on c, later.
    t.elapse(Duration::from_secs(2));
    t.focus(h[2]);
    assert_eq!(
        t.focused(),
        Some(h[2]),
        "the user's focus of c was taken for the echo of a raise long past"
    );
}

#[test]
fn echoes_waited_for_are_capped_and_go_with_their_window() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    for _ in 0..(3 * super::RAISE_ECHO_CAP) {
        t.r.expect_echo(h[1]);
    }
    assert_eq!(t.r.raise_echo.len(), super::RAISE_ECHO_CAP);
    t.fake().remove_window(h[1]);
    t.pump();
    assert!(
        t.r.raise_echo.is_empty(),
        "a closed window's echoes are not waited for"
    );
    assert_eq!(t.fake().forgotten(), [h[1]]);
}

#[test]
fn a_window_that_vanishes_unannounced_is_forgotten_by_the_platform_too() {
    // Chromium and Electron skip the destroy notification: the core's
    // forgetting is the only word the backend gets to drop its entry.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    t.fake().vanish_window(h[1]);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert!(!t.r.by_handle.contains_key(&h[1]));
    assert_eq!(t.fake().forgotten(), [h[1]]);
}

#[test]
fn the_idle_sweep_drops_stale_echoes_and_hands_the_platform_what_it_manages() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    t.r.expect_echo(h[0]);
    // Within the echo's window the sweep leaves it alone.
    t.r.sweep_idle(t.now);
    assert_eq!(t.r.raise_echo.len(), 1);
    t.now += crate::idle::SWEEP_EVERY;
    t.r.sweep_idle(t.now);
    assert!(t.r.raise_echo.is_empty());
    let sweeps = t.fake().sweeps();
    assert_eq!(sweeps.len(), 2);
    let (at, mut managed) = sweeps[1].clone();
    managed.sort_by_key(|w| w.0);
    assert_eq!(at, t.now);
    assert_eq!(managed, h);
}

#[test]
fn fullscreen_fills_the_visible_rect_and_toggles_back() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[0]);
    t.ok("fullscreen");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    assert_eq!(
        t.frame(h[1]),
        r(500.0, 0.0, 500.0, H),
        "still laid out behind"
    );
    t.ok("fullscreen off");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
}

/// Two tiles, `a` in Tatami's fullscreen and focused; the platform's
/// `fullscreen_gives_way` as asked.
fn fullscreen_a(gives_way: bool) -> (T, Vec<WindowHandle>) {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.fake().set_fullscreen_gives_way(gives_way);
    t.focus(h[0]);
    t.ok("fullscreen");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    (t, h)
}

#[test]
fn a_new_window_takes_its_workspace_out_of_fullscreen_where_the_platform_says_so() {
    // X11 (megabox, 2026-12-01 under dwm): a fullscreen window stacked over
    // the workspace hid a new window that had the keyboard. The newcomer is
    // tiled beside it instead, and focused.
    let (mut t, h) = fullscreen_a(true);
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let n = t.fake().add_window(pid, "new", r(10.0, 10.0, 100.0, 100.0));
    t.settle();
    let ws = t.r.wins[t.r.by_handle[&n]].ws;
    assert_eq!(t.r.workspaces[ws].fullscreen, None);
    assert_eq!(
        t.r.wins[t.r.by_handle[&h[0]]].w.kind,
        WindowKind::Tiled,
        "out of fullscreen"
    );
    assert_eq!(t.order(), ["a", "new", "b"]);
    assert!(t.frame(h[0]).w < W / 2.0, "a is a tile again");
    assert!(t.frame(n).w > 300.0, "the newcomer has its own tile");
    assert!(
        t.frame(n).x >= t.frame(h[0]).x + t.frame(h[0]).w,
        "beside a, not under it"
    );
    assert_eq!(t.focused(), Some(n));
}

#[test]
fn macos_keeps_its_fullscreen_when_a_window_opens() {
    // `fullscreen_gives_way` false (macOS, and the default): unchanged.
    let (mut t, h) = fullscreen_a(false);
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let n = t.fake().add_window(pid, "new", r(10.0, 10.0, 100.0, 100.0));
    t.settle();
    let ws = t.r.wins[t.r.by_handle[&n]].ws;
    let fs = t.r.by_handle[&h[0]];
    assert_eq!(t.r.workspaces[ws].fullscreen, Some(fs));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
}

#[test]
fn a_dialog_or_a_window_elsewhere_leaves_fullscreen_alone() {
    // A dialog floats over the fullscreen window; nothing is re-tiled.
    let (mut t, h) = fullscreen_a(true);
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let modal = Shape {
        modal: true,
        ..Shape::document()
    };
    let d = t
        .fake()
        .add_window_with(pid, "Save?", r(350.0, 350.0, 300.0, 150.0), modal);
    t.settle();
    assert_eq!(t.r.wins[t.r.by_handle[&d]].w.kind, WindowKind::Floating);
    let fs = t.r.by_handle[&h[0]];
    let ws = t.r.wins[fs].ws;
    assert_eq!(t.r.workspaces[ws].fullscreen, Some(fs), "still fullscreen");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));

    // A window opening on another monitor: that monitor's workspace.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    f.set_fullscreen_gives_way(true);
    let mut t = start(f, cfg(), None);
    t.focus(h[0]);
    t.ok("fullscreen");
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let n = t
        .fake()
        .add_window(pid, "there", r(W + 10.0, 10.0, 100.0, 100.0));
    t.settle();
    let fs = t.r.by_handle[&h[0]];
    assert_ne!(t.r.wins[t.r.by_handle[&n]].ws, t.r.wins[fs].ws);
    assert_eq!(
        t.r.workspaces[t.r.wins[fs].ws].fullscreen,
        Some(fs),
        "another monitor's window leaves it alone"
    );
}

/// A launcher's panel (a float) closes: on X11 nobody hands the focus
/// on, so the window that had it before the panel takes it back (Pluck's
/// panel left the keyboard on the root under Tatami, 2026-12-02). macOS
/// says who has it next itself, and is left to.
#[test]
fn a_float_that_goes_hands_the_keyboard_back_where_it_was() {
    for x11 in [true, false] {
        let (f, h) = fake_with(
            vec![mon("m1", 0.0)],
            &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
        );
        f.set_hands_focus_on(!x11);
        let mut t = start(f, cfg(), None);
        t.focus(h[0]);
        let pid = t.fake().add_app("pluck", "pluck");
        let fixed = Shape {
            resizable: false,
            modal: false,
            zoomable: Some(false),
        };
        let panel = t
            .fake()
            .add_window_with(pid, "panel", r(300.0, 200.0, 400.0, 200.0), fixed);
        t.settle();
        assert_eq!(t.r.wins[t.r.by_handle[&panel]].w.kind, WindowKind::Floating);
        t.focus(panel);
        assert_eq!(t.focused(), Some(panel));
        t.calls();
        t.fake().remove_window(panel);
        t.settle();
        if x11 {
            assert_eq!(t.focused(), Some(h[0]), "back to the window it came from");
            assert!(
                t.calls().contains(&FakeCall::Raise(h[0])),
                "and given the keyboard"
            );
        } else {
            assert_eq!(t.focused(), None, "macOS names the next focus itself");
        }
    }
}

#[test]
fn resize_width_and_set() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[0]);
    t.ok("resize width +100");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 600.0, H));
    t.ok("resize smart 300");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 300.0, H));
    t.ok("balance-sizes");
    assert_eq!(t.frame(h[0]).w, 500.0);
}

#[test]
fn join_and_flatten() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.a", "b", 300.0),
            win("com.a", "c", 600.0),
        ],
    );
    t.focus(h[2]);
    t.ok("join-with left");
    assert_eq!(t.frame(h[1]), r(500.0, 0.0, 500.0, 400.0));
    assert_eq!(t.frame(h[2]), r(500.0, 400.0, 500.0, 400.0));
    t.ok("flatten-workspace-tree");
    assert_eq!(t.frame(h[2]).h, H);
}

// ---- keys ---------------------------------------------------------------------

#[test]
fn alt_h_is_swallowed_and_focus_moves_on_drain() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[1]);
    t.calls();
    t.key(RawKeyEvent::Flags { mods: alt() });
    assert_eq!(t.key(down(K_H, alt())), KeyDisposition::Swallow);
    assert!(
        t.calls().is_empty(),
        "the tap callback never touches the platform"
    );
    assert_eq!(t.focused(), Some(h[1]));
    t.drain();
    assert_eq!(t.focused(), Some(h[0]));
}

#[test]
fn unbound_alt_x_passes_through() {
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[]);
    assert_eq!(t.key(down(K_X, alt())), KeyDisposition::Pass);
    assert_eq!(t.key(down(K_H, Mods::default())), KeyDisposition::Pass);
}

#[test]
fn a_flash_is_said_in_the_status_for_as_long_as_asked() {
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[]);
    let msg = "config.toml did not load: default keys".to_string();
    t.r.flash(msg.clone(), t.now, Duration::from_secs(15));
    t.drain();
    let said = format!("[1] · {msg}");
    assert!(t.calls().contains(&FakeCall::Status(said)), "said at once");
    t.elapse(Duration::from_secs(10));
    t.drain();
    assert!(
        !t.calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Status(s) if !s.contains(&msg))),
        "still said after 10 s"
    );
    t.elapse(Duration::from_secs(6));
    t.drain();
    assert!(
        t.calls().contains(&FakeCall::Status("[1]".into())),
        "gone after 15 s"
    );
}

#[test]
fn alt_w_then_c_makes_a_workspace_asks_its_name_and_leaves_the_mode() {
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    t.key(RawKeyEvent::Flags { mods: alt() });
    assert_eq!(t.key(down(K_W, alt())), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(t.r.keys.mode(), Some("workspaces"));
    assert!(
        t.calls()
            .contains(&FakeCall::Status("[1] WORKSPACES".into()))
    );
    // `3` is no longer bound: workspaces are picked by name on alt+o.
    assert_eq!(t.key(down(K_3, alt())), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(t.visible_name("m1"), "1");
    t.key(down(K_W, alt()));
    t.drain();
    assert_eq!(t.key(down(K_C, alt())), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(t.visible_name("m1"), "2");
    assert_eq!(t.r.keys.mode(), None);
    assert!(t.r.prompt.is_some(), "the sheet asks the name, mode or not");
    assert!(t.calls().contains(&FakeCall::Status("[2]".into())));
    let ev = t.broadcasts();
    assert!(ev.contains(&IpcEvent::ModeChanged {
        mode: Some("workspaces".into())
    }));
    assert!(ev.contains(&IpcEvent::ModeChanged { mode: None }));
}

#[test]
fn alt_r_is_sticky_and_h_resizes_each_time() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[1]);
    t.key(down(K_R, alt()));
    t.key(RawKeyEvent::Flags {
        mods: Mods::default(),
    });
    assert_eq!(t.key(down(K_H, Mods::default())), KeyDisposition::Swallow);
    assert_eq!(t.key(down(K_H, Mods::default())), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(t.r.keys.mode(), Some("resize"));
    assert_eq!(t.frame(h[1]), r(600.0, 0.0, 400.0, H));
}

/// The text of the one-line sheet `c` at `w` columns.
fn line_text(c: &crate::OverlayContent, w: usize) -> String {
    let (runs, layout) = crate::sheet::compose(c, w, 30);
    assert_eq!(layout.lines(), 1);
    runs.iter().map(|(_, s)| s.as_str()).collect()
}

/// The content last shown, laid out by `sheet::compose` as a backend does.
fn shown_content(t: &T) -> crate::OverlayContent {
    t.r.overlay_content(&t.r.keys.level())
}

/// Hold alt until the which-key clock opens the sheet.
fn hold_alt(t: &mut T) {
    t.key(RawKeyEvent::Flags { mods: alt() });
    t.drain();
    let due = t.r.next_due().expect("which-key clock armed");
    t.now = due;
    let o = t.r.on_timer(due);
    t.out.extend(o);
}

const K_RBRACKET: u16 = 0x1E;
const K_LBRACKET: u16 = 0x21;
const K_TAB: u16 = 0x30;
const K_SLASH: u16 = 0x2C;
const K_ESC: u16 = 0x35;

#[test]
fn holding_alt_shows_one_line_of_topics_and_release_hides_it() {
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[]);
    t.key(RawKeyEvent::Flags { mods: alt() });
    t.drain();
    assert!(!t.calls().iter().any(|c| matches!(c, FakeCall::Overlay(_))));
    hold_alt(&mut t);
    assert!(t.calls().contains(&FakeCall::Overlay(Some("alt".into()))));
    let c = shown_content(&t);
    assert!(c.rows.is_empty(), "no columns of rows any more");
    for w in [80, 120] {
        let text = line_text(&c, w);
        assert!(text.chars().count() <= w, "{text}");
        assert!(text.starts_with("alt+m move  alt+r resize"), "{text}");
        assert!(text.ends_with("alt+] next  alt+/ keys"), "{text}");
        // Keys to press, not the topics' names on their own.
        for word in ["windows", "layout", "modes"] {
            assert!(!text.contains(&format!("  {word}  ")), "{text}");
        }
    }
    // With room, the everyday keys after the mode chords.
    let text = line_text(&c, 120);
    assert!(
        text.contains("alt+o overview  alt+h/j/k/l focus  alt+] next"),
        "{text}"
    );
    t.key(RawKeyEvent::Flags {
        mods: Mods::default(),
    });
    t.drain();
    assert!(t.calls().contains(&FakeCall::Overlay(None)));
}

#[test]
fn alt_bracket_steps_the_held_sheet_and_nothing_else() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[1]);
    let frames = (t.frame(h[0]), t.frame(h[1]));
    // Not shown: alt+] is the app's, as every unbound alt chord is.
    assert_eq!(t.key(down(K_RBRACKET, alt())), KeyDisposition::Pass);
    t.key(RawKeyEvent::Flags {
        mods: Mods::default(),
    });
    t.drain();
    hold_alt(&mut t);
    // X11 grabs it only while the sheet is up.
    assert!(scope_has(&mut t, "alt+]") && scope_has(&mut t, "alt+["));
    let first = line_text(&shown_content(&t), 200);
    assert_eq!(t.key(down(K_RBRACKET, alt())), KeyDisposition::Swallow);
    assert_eq!(
        t.key(RawKeyEvent::Up {
            keycode: K_RBRACKET,
            mods: alt()
        }),
        KeyDisposition::Swallow,
        "its release is not left to the app"
    );
    t.drain();
    let second = line_text(&shown_content(&t), 200);
    assert!(
        second.starts_with("windows:  alt+h/j/k/l focus"),
        "{second}"
    );
    // Back, and back again past the start: the last mode's keys.
    t.key(down(K_LBRACKET, alt()));
    t.drain();
    assert_eq!(line_text(&shown_content(&t), 200), first);
    t.key(down(K_LBRACKET, alt()));
    t.drain();
    let last = line_text(&shown_content(&t), 200);
    assert!(last.starts_with("alt+w workspaces:  "), "{last}");
    // Nothing moved, nothing focused, no mode.
    assert_eq!((t.frame(h[0]), t.frame(h[1])), frames);
    assert_eq!(t.focused(), Some(h[1]));
    assert_eq!(t.r.keys.mode(), None);
    // A bound chord with the sheet up still does its job, and the
    // sheet opens on its first page next time.
    assert_eq!(t.key(down(K_H, alt())), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(t.focused(), Some(h[0]));
    t.key(RawKeyEvent::Flags {
        mods: Mods::default(),
    });
    t.drain();
    assert!(!scope_has(&mut t, "alt+]"), "ungrabbed with the sheet gone");
    hold_alt(&mut t);
    assert_eq!(line_text(&shown_content(&t), 200), first);
}

/// Whether the keys the platform was last told to grab include `chord`
/// (always, when it grabs every key).
fn scope_has(t: &mut T, chord: &str) -> bool {
    let want = tatami_keymap::KeyChord::parse(chord).unwrap();
    match t.fake().key_scope() {
        Some(crate::KeyScope::All) => true,
        Some(crate::KeyScope::Chords(c)) => c.contains(&want),
        None => false,
    }
}

#[test]
fn a_mode_sheet_is_one_line_tab_pages_it_and_alt_slash_opens_its_keys() {
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[]);
    let c =
        t.r.overlay_content(&tatami_keymap::Level::Mode("workspaces".into()));
    assert_eq!(c.title, "alt w  workspaces");
    let full = line_text(&c, 200);
    assert!(
        full.starts_with("workspaces:  c new workspace  l/h "),
        "{full}"
    );
    assert!(full.ends_with("Esc back  alt+/ keys"), "{full}");
    // Narrow, it pages and Tab says so.
    let narrow = line_text(&c, 80);
    assert!(narrow.contains("... 1/"), "{narrow}");
    assert!(
        narrow.ends_with("tab more  Esc back  alt+/ keys"),
        "{narrow}"
    );
    // In the mode, past the delay: Tab steps the line, the mode stays.
    t.key(down(K_W, alt()));
    t.key(RawKeyEvent::Flags {
        mods: Mods::default(),
    });
    t.drain();
    let due = t.r.next_due().expect("the mode's sheet is due");
    t.now = due;
    let o = t.r.on_timer(due);
    t.out.extend(o);
    assert!(t.r.keys.sheet_visible());
    let none = Mods::default();
    assert_eq!(t.key(down(K_TAB, none)), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(t.r.keys.mode(), Some("workspaces"));
    assert_eq!(t.r.sheet_step, 1);
    // alt+/ is not bound in the mode: it opens the help on the mode.
    assert_eq!(t.key(down(K_SLASH, alt())), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(t.r.keys.mode(), None);
    let v = t.r.help_view.as_ref().expect("the help is open");
    let vis = v.nav.visible(&v.help);
    assert_eq!(vis.topics[0].title, "Here: alt+w  workspaces");
    assert!(vis.rows.iter().any(|r| r.row.keys == "c"));
    t.key(down(K_ESC, none));
    t.drain();
    assert!(t.r.help_view.is_none());
}

#[test]
fn alt_slash_opens_the_key_help_typing_filters_and_esc_closes() {
    const K_O: u16 = 0x1F;
    const K_K: u16 = 0x28;
    const K_RIGHT: u16 = 0x7C;
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[1]);
    t.calls();
    assert_eq!(t.key(down(K_SLASH, alt())), KeyDisposition::Swallow);
    t.key(RawKeyEvent::Flags {
        mods: Mods::default(),
    });
    t.drain();
    assert!(t.calls().contains(&FakeCall::Overlay(Some("keys".into()))));
    // It opens on the everyday keys, every topic listed beside them.
    let view = t.r.help_view.as_ref().unwrap();
    let v = view.nav.visible(&view.help);
    assert_eq!(v.topics[0].title, "Here: windows");
    assert!(v.topics.len() > 10);
    // Right switches topic; typing filters every topic.
    let none = Mods::default();
    t.key(down(K_RIGHT, none));
    t.drain();
    let view = t.r.help_view.as_ref().unwrap();
    assert_eq!(view.nav.visible(&view.help).topic, Some(1));
    for k in [K_W, K_O, K_R, K_K] {
        assert_eq!(t.key(down(k, none)), KeyDisposition::Swallow);
    }
    t.drain();
    let titles: Vec<String> = t
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Overlay(Some(s)) => Some(s),
            _ => None,
        })
        .collect();
    assert!(
        titles
            .last()
            .is_some_and(|s| s.starts_with("keys: work  (")),
        "{titles:?}"
    );
    let view = t.r.help_view.as_ref().unwrap();
    assert_eq!(view.nav.filter, "work");
    let hits = view.nav.visible(&view.help);
    assert!(hits.rows.len() > 3 && hits.rows.len() < view.help.rows().len());
    assert!(
        hits.rows.iter().any(|h| h.topic == "alt+w  workspaces")
            && hits.rows.iter().any(|h| h.topic == "windows"),
        "the filter spans topics"
    );
    // Esc clears the text, a second Esc closes.
    t.key(down(K_ESC, none));
    t.drain();
    assert!(t.calls().contains(&FakeCall::Overlay(Some("keys".into()))));
    t.key(down(K_ESC, none));
    t.drain();
    assert!(t.calls().contains(&FakeCall::Overlay(None)));
    assert!(t.r.help_view.is_none());
    // A leader chord closes it and still does its job.
    t.key(down(K_SLASH, alt()));
    t.drain();
    assert!(t.r.help_view.is_some());
    assert_eq!(t.key(down(K_H, alt())), KeyDisposition::Swallow);
    t.drain();
    assert!(t.r.help_view.is_none());
    assert_eq!(t.focused(), Some(h[0]));
    // `tatami keys` opens it too; alt+/ closes it again.
    t.ok("keys");
    assert!(t.r.help_view.is_some());
    assert_eq!(t.key(down(K_SLASH, alt())), KeyDisposition::Swallow);
    t.drain();
    assert!(t.r.help_view.is_none());
    assert!(t.calls().contains(&FakeCall::Overlay(None)));
}

#[test]
fn alt_slash_on_the_overview_opens_the_help_on_its_keys() {
    let (mut t, _) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.ok("overview");
    assert!(t.r.overview);
    let c = t.r.overview_content();
    assert_eq!(
        c.exit_hint,
        "↑↓ move  Enter go  / search  ? keys  Esc close"
    );
    assert_eq!(t.key(down(K_SLASH, alt())), KeyDisposition::Swallow);
    t.drain();
    assert!(!t.r.overview, "the overview is put away");
    let v = t.r.help_view.as_ref().expect("the help is open");
    let vis = v.nav.visible(&v.help);
    assert_eq!(vis.topics[0].title, "Here: alt+o  overview");
    assert!(vis.rows.iter().any(|r| r.row.keys == "q  ⇧⌫"));
}

/// Every chord of the effective keymap (the preset, a key the user
/// rebound, one they added) does what the keymap says with the leader's
/// sheet up, exactly as with it down: the step keys take nothing bound.
#[test]
fn every_chord_dispatches_as_before_with_the_sheet_up() {
    let (mut t, _) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let bind = |t: &mut T, k: &str, a: &str| {
        t.r.keymap.bind(
            None,
            tatami_keymap::KeyChord::parse(k).unwrap(),
            tatami_protocol::Action::parse_chain(a).unwrap(),
        );
    };
    bind(&mut t, "alt+f", "balance-sizes");
    bind(&mut t, "alt+g", "flatten-workspace-tree");
    t.r.key_scope = None;
    let code_of = |k: tatami_keymap::KeyName| {
        (0u16..0x80).find(|&c| tatami_keymap::keycode::mac::keyname_from_keycode(c) == Some(k))
    };
    let chords: Vec<(tatami_keymap::KeyChord, Vec<tatami_protocol::Action>)> =
        t.r.keymap
            .direct()
            .iter()
            .map(|(c, a)| (*c, a.to_vec()))
            .collect();
    assert!(chords.len() > 30);
    for sheet in [false, true] {
        for (chord, actions) in &chords {
            // Start each from normal mode, the sheet up or not.
            let ch = t.r.keys.enter_mode(None, t.now);
            t.r.set_overlay(ch);
            t.r.help_view = None;
            t.r.key_queue.clear();
            t.drain();
            t.key(RawKeyEvent::Flags {
                mods: Mods::default(),
            });
            if sheet {
                hold_alt(&mut t);
                assert!(t.r.keys.sheet_visible());
            }
            let mods = Mods {
                alt: chord.mods.alt,
                shift: chord.mods.shift,
                ctrl: chord.mods.ctrl,
                cmd: chord.mods.cmd,
            };
            let code = code_of(chord.key).unwrap_or_else(|| panic!("{chord}: no keycode"));
            assert_eq!(
                t.key(down(code, mods)),
                KeyDisposition::Swallow,
                "{chord} (sheet {sheet})"
            );
            let want: Vec<tatami_protocol::Action> = actions
                .iter()
                .filter(|a| !a.is_mode_change())
                .cloned()
                .collect();
            assert_eq!(t.r.key_queue, want, "{chord} (sheet {sheet})");
            if let [tatami_protocol::Action::Mode(m)] = &actions[..] {
                assert_eq!(t.r.keys.mode(), Some(m.as_str()), "{chord}");
            }
            if let [tatami_protocol::Action::Help] = &actions[..] {
                assert!(t.r.help_view.is_some(), "{chord}");
            }
            t.r.key_queue.clear();
            t.key(RawKeyEvent::Up {
                keycode: code,
                mods,
            });
        }
    }
}

#[test]
fn trigger_binding_runs_the_bound_actions() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[1]);
    t.ok("trigger-binding alt+h");
    assert_eq!(t.focused(), Some(h[0]));
}

// ---- restore -----------------------------------------------------------------

fn saved_win(bundle: &str, title: &str) -> SavedWindow {
    SavedWindow {
        bundle_id: Some(bundle.into()),
        app: bundle.replace("com.", ""),
        title: title.into(),
        subrole: "AXStandardWindow".into(),
        pid: None,
        cg_id: None,
        size: None,
    }
}

fn saved_two(first: SavedWindow, second: SavedWindow) -> SavedState {
    SavedState {
        one_window_each: false,
        version: 1,
        saved_at: String::new(),
        model: "per-monitor".into(),
        focused_monitor: Some("m1".into()),
        monitors: vec![SavedMonitor {
            uuid: "m1".into(),
            name: String::new(),
            frame: r(0.0, 0.0, W, H),
            active: "1".into(),
            workspaces: vec![SavedWorkspace {
                name: "1".into(),
                root: SavedNode::Container {
                    ratio: None,
                    layout: Layout::HTiles,
                    weight: 1.0,
                    children: vec![
                        SavedNode::Window {
                            weight: 1.0,
                            window: first,
                        },
                        SavedNode::Window {
                            weight: 1.0,
                            window: second,
                        },
                    ],
                },
                floating: Vec::new(),
                focused: Some(0),
                keep: false,
            }],
        }],
    }
}

#[test]
fn restore_launches_the_missing_app_and_fills_its_slot_in_order() {
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.term", "shell", 0.0)]);
    let saved = saved_two(
        saved_win("com.mail", "Inbox"),
        saved_win("com.term", "shell"),
    );
    let mut t = start(f, cfg(), Some(saved));
    // `start` drained the calls; the launch happened inside `new`.
    assert_eq!(t.order(), ["?", "shell"]);
    assert_eq!(
        t.frame(h[0]),
        r(500.0, 0.0, 500.0, H),
        "right slot, left reserved"
    );
    assert!(t.r.restore.is_some());
    let pid = t.fake().add_app("com.mail", "mail");
    let m = t.fake().add_window(pid, "Inbox", r(0.0, 0.0, 200.0, 200.0));
    t.settle();
    assert_eq!(t.order(), ["Inbox", "shell"]);
    assert_eq!(t.frame(m), r(0.0, 0.0, 500.0, H));
    assert!(t.r.restore.is_none(), "session over");
    assert!(t.broadcasts().contains(&IpcEvent::Restore {
        pending: 0,
        total: 2
    }));
}

#[test]
fn restore_calls_launch_once_for_a_missing_app() {
    let (f, _) = fake_with(vec![mon("m1", 0.0)], &[win("com.term", "shell", 0.0)]);
    let saved = saved_two(
        saved_win("com.mail", "Inbox"),
        saved_win("com.mail", "Drafts"),
    );
    let now = Instant::now();
    let mut r = Reactor::new(f, cfg(), Some(saved), now);
    let launches: Vec<FakeCall> = r
        .platform()
        .take_calls()
        .into_iter()
        .filter(|c| matches!(c, FakeCall::Launch(_)))
        .collect();
    assert_eq!(launches, [FakeCall::Launch("com.mail".into())]);
}

#[test]
fn restore_deadline_prunes_the_placeholder() {
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.term", "shell", 0.0)]);
    let saved = saved_two(
        saved_win("com.mail", "Inbox"),
        saved_win("com.term", "shell"),
    );
    let mut t = start(f, cfg(), Some(saved));
    assert_eq!(t.frame(h[0]).w, 500.0);
    t.now += Duration::from_secs(61);
    let o = t.r.on_timer(t.now);
    t.out.extend(o);
    t.settle();
    assert_eq!(t.order(), ["shell"]);
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    assert!(t.r.restore.is_none());
}

#[test]
fn restore_ignores_a_state_from_another_model() {
    let (f, _) = fake_with(vec![mon("m1", 0.0)], &[win("com.term", "shell", 0.0)]);
    let mut saved = saved_two(saved_win("com.mail", "Inbox"), saved_win("com.term", "x"));
    saved.model = "shared".into();
    let t = start(f, cfg(), Some(saved));
    assert!(t.r.restore.is_none());
    assert_eq!(t.order(), ["shell"]);
}

fn three_with_nested() -> (T, Vec<WindowHandle>) {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 300.0),
            win("com.c", "c", 600.0),
        ],
    );
    t.focus(h[2]);
    t.ok("join-with left");
    t.ok("resize height +100");
    (t, h)
}

fn shape(n: &SavedNode) -> String {
    match n {
        SavedNode::Window { weight, window } => format!("{}:{weight:.2}", window.title),
        SavedNode::Container {
            layout,
            weight,
            children,
            ..
        } => {
            let inner: Vec<String> = children.iter().map(shape).collect();
            format!("{layout}:{weight:.2}[{}]", inner.join(", "))
        }
    }
}

#[test]
fn snapshot_then_restore_reproduces_order_layouts_and_weights() {
    let (t, _) = three_with_nested();
    let snap = t.r.snapshot();
    let before = shape(&snap.monitors[0].workspaces[0].root);
    assert!(before.starts_with("h_tiles"), "{before}");
    assert!(before.contains("v_tiles"), "{before}");
    let (f, _) = fake_with(
        vec![mon("m1", 0.0)],
        &[
            win("com.c", "c", 600.0),
            win("com.b", "b", 300.0),
            win("com.a", "a", 0.0),
        ],
    );
    let t2 = start(f, cfg(), Some(snap));
    let after = shape(&t2.r.snapshot().monitors[0].workspaces[0].root);
    assert_eq!(after, before);
    assert!(t2.r.restore.is_none(), "every window matched");
}

#[test]
fn a_restore_waits_for_trust_before_giving_up() {
    // A saved layout with a window of an app that is not running, loaded
    // by a daemon without Accessibility: the slot must wait for trust,
    // then get the full timeout.
    let (t, _) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut saved = t.r.snapshot();
    let SavedNode::Container { children, .. } = &mut saved.monitors[0].workspaces[0].root else {
        panic!("root is a container");
    };
    let mut ghost = children[0].clone();
    if let SavedNode::Window { window, .. } = &mut ghost {
        window.bundle_id = Some("com.gone".into());
        window.app = "Gone".into();
        window.pid = None;
        window.cg_id = None;
    }
    children.push(ghost);
    let (f, _) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg(), Some(saved));
    assert!(t.r.restore.is_some(), "the ghost's slot is pending");
    t.event(PlatformEvent::TrustChanged(false));
    t.now += Duration::from_secs(120);
    let o = t.r.on_timer(t.now);
    t.out.extend(o);
    t.settle();
    assert!(
        t.r.restore.is_some(),
        "untrusted: nothing seen yet, keep waiting"
    );
    t.event(PlatformEvent::TrustChanged(true));
    t.now += Duration::from_secs(30);
    let o = t.r.on_timer(t.now);
    t.out.extend(o);
    t.settle();
    assert!(t.r.restore.is_some(), "the clock started at trust");
    t.now += Duration::from_secs(40);
    let o = t.r.on_timer(t.now);
    t.out.extend(o);
    t.settle();
    assert!(t.r.restore.is_none(), "given up after the full timeout");
}

/// `(workspace name, window titles in tree order)` per workspace of the
/// first monitor.
fn titles_by_workspace(saved: &SavedState) -> Vec<(String, Vec<String>)> {
    fn walk(n: &SavedNode, out: &mut Vec<String>) {
        match n {
            SavedNode::Window { window, .. } => out.push(window.title.clone()),
            SavedNode::Container { children, .. } => children.iter().for_each(|c| walk(c, out)),
        }
    }
    saved.monitors[0]
        .workspaces
        .iter()
        .map(|w| {
            let mut t = Vec::new();
            walk(&w.root, &mut t);
            (w.name.clone(), t)
        })
        .collect()
}

#[test]
fn trust_arriving_puts_the_present_windows_into_their_saved_slots() {
    // A daemon that starts without Accessibility sees no window. When
    // trust arrives, the rescan must fill the saved slots with the windows
    // that were there all along, not open a workspace per window and let
    // the slots time out.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 400.0),
            win("com.c", "c", 800.0),
        ],
    );
    t.focus(h[2]);
    t.ok("move-node-to-workspace 2");
    let saved = t.r.snapshot();
    let want = titles_by_workspace(&saved);
    assert_eq!(
        want,
        vec![
            ("1".to_string(), vec!["a".to_string(), "b".to_string()]),
            ("2".to_string(), vec!["c".to_string()]),
        ]
    );

    let (f, _) = fake_with(vec![mon("m1", 0.0)], &[]);
    let mut t = start(f, cfg_own(), Some(saved));
    t.event(PlatformEvent::TrustChanged(false));
    assert!(t.r.restore.is_some(), "every slot is pending");
    // The windows exist; untrusted, nothing reported them.
    for (bundle, title, x) in [
        ("com.a", "a", 0.0),
        ("com.b", "b", 400.0),
        ("com.c", "c", 800.0),
    ] {
        let pid = t.fake().add_app(bundle, title);
        t.fake().add_window(pid, title, r(x, 100.0, 300.0, 300.0));
    }
    t.fake().take_events();
    t.event(PlatformEvent::TrustChanged(true));
    assert!(t.r.restore.is_none(), "every slot filled at trust");
    assert_eq!(titles_by_workspace(&t.r.snapshot()), want);
}

#[test]
fn live_restore_reslots_existing_windows() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let snap = t.r.snapshot();
    t.focus(h[0]);
    t.ok("move right");
    assert_eq!(t.order(), ["b", "a"]);
    let o = t.r.restore(snap, t.now);
    t.out.extend(o);
    t.settle();
    assert_eq!(t.order(), ["a", "b"]);
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
}

#[test]
fn snapshot_records_active_focus_and_floating() {
    let mut c = cfg();
    c.rules = vec![Rule {
        app_id: Some("com.f".into()),
        float: true,
        ..Rule::default()
    }];
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.f", "f", 200.0)],
    );
    let mut t = start(f, c, None);
    t.focus(h[0]);
    let s = t.r.snapshot();
    let m = &s.monitors[0];
    assert_eq!(m.active, "1");
    let ws = &m.workspaces[0];
    assert_eq!(ws.focused, Some(0));
    assert_eq!(ws.floating[0].frame, r(200.0, 100.0, 300.0, 300.0));
    assert_eq!(ws.floating[0].window.title, "f");
    assert_eq!(s.focused_monitor.as_deref(), Some("m1"));
}

// ---- config, lifecycle, requests ------------------------------------------------

#[test]
fn reload_config_applies_new_gaps() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let mut c = cfg();
    c.gaps.inner = 20;
    let o = t.r.reload_config(c, t.now);
    t.out.extend(o);
    t.settle();
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 490.0, H));
    assert_eq!(t.frame(h[1]), r(510.0, 0.0, 490.0, H));
}

#[test]
fn shutdown_unparks_everything_and_clears_the_ui() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.ok("workspace 2");
    let mons = [r(0.0, 0.0, W, H)];
    assert!(is_parked(&t.frame(h[0]), &mons));
    t.calls();
    t.r.shutdown();
    assert!(!is_parked(&t.frame(h[0]), &mons));
    assert!(!is_parked(&t.frame(h[1]), &mons));
    let calls = t.calls();
    assert!(calls.contains(&FakeCall::Overlay(None)));
    assert!(calls.contains(&FakeCall::Status(String::new())));
}

#[test]
fn enable_off_releases_windows_and_on_takes_them_back() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.ok("workspace 2");
    t.ok("enable off");
    let mons = [r(0.0, 0.0, W, H)];
    assert!(!is_parked(&t.frame(h[0]), &mons));
    t.fake().user_set_frame(h[1], r(5.0, 5.0, 100.0, 100.0));
    t.settle();
    assert_eq!(t.frame(h[1]), r(5.0, 5.0, 100.0, 100.0), "not managed");
    t.ok("enable on");
    assert!(is_parked(&t.frame(h[0]), &mons), "workspace 2 still shown");
}

#[test]
fn a_laptop_carried_to_another_desk_spreads_its_monitors_across_the_new_ones() {
    // The work laptop on the home dock for the first time: the two work
    // monitors vanish and three home monitors arrive in one change. The
    // work layouts used to fold onto the leftmost remaining screen, the
    // laptop's own, piling every window there while the big monitors sat
    // empty. They pair up left to right instead.
    let (mut t, h) = setup(
        vec![mon("lap", 0.0), mon("w1", W), mon("w2", 2.0 * W)],
        &[
            win("com.a", "a", 1200.0),
            win("com.b", "b", 1300.0),
            win("com.c", "c", 2200.0),
        ],
    );
    assert_eq!(t.frame(h[2]), r(2.0 * W, 0.0, W, H));
    t.replug(vec![
        mon("lap", 0.0),
        mon("h1", W),
        mon("h2", 2.0 * W),
        mon("h3", 3.0 * W),
    ]);
    assert_eq!(t.r.order.len(), 4);
    assert_eq!(t.frame(h[0]), r(W, 0.0, 500.0, H), "w1's pair lands on h1");
    assert_eq!(t.frame(h[1]), r(W + 500.0, 0.0, 500.0, H));
    assert_eq!(
        t.frame(h[2]),
        r(2.0 * W, 0.0, W, H),
        "w2's window lands on h2"
    );
}

fn cfg_keep() -> Config {
    let mut c = cfg();
    c.desks.fewer_monitors = tatami_config::FewerMonitors::Keep;
    c
}

#[test]
fn a_removed_monitor_hands_its_workspaces_over_whole_and_gets_them_back() {
    // `fewer_monitors = "keep"`: the move alone. Names are unique, so
    // nothing merges: `web` arrives on m1 as it was, hidden, and a keeps
    // m1. Plugged back with the desk saved, web goes home.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.c", "c", 1200.0),
            win("com.d", "d", 1600.0),
        ],
    );
    let mut t = start(f, cfg_keep(), None);
    t.focus(h[0]);
    t.ok("rename-workspace 2 web");
    let web = t.ws_of(h[1]);
    let saved = t.r.snapshot();
    t.replug(vec![mon("m1", 0.0)]);
    assert_eq!(t.r.order.len(), 1);
    let m1 = t.mon_id("m1");
    assert_eq!(t.r.ws_monitor(web), m1);
    assert_eq!(t.r.ws_name(web), "web", "same name");
    assert_eq!(t.tiles_in(web), [h[1], h[2]], "same windows, together");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a keeps m1 to itself");
    let mons = [r(0.0, 0.0, W, H)];
    assert!(is_parked(&t.frame(h[1]), &mons) && is_parked(&t.frame(h[2]), &mons));
    assert!(t.broadcasts().contains(&IpcEvent::MonitorsChanged {
        monitors: vec!["m1".into()]
    }));
    // On the laptop it is one name away.
    t.ok("workspace web");
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, 500.0, H));
    t.ok("workspace 1");
    // m2 returns: the daemon restores the desk it filed.
    t.replug(vec![mon("m1", 0.0), mon("m2", W)]);
    let out = t.r.restore_desk(saved, false, t.now);
    t.out.extend(out);
    t.settle();
    let m2 = t.mon_id("m2");
    assert_eq!(t.r.ws_monitor(web), m2, "web is m2's again");
    assert_eq!(t.r.model.visible_on(m2), Some(web));
    assert!(t.r.model.is_kept(web));
    assert_eq!(t.frame(h[1]), r(W, 0.0, 500.0, H));
    assert_eq!(t.frame(h[2]), r(W + 500.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    assert_eq!(
        workspaces(&mut t),
        [ws_row("1", 1, true, false), ws_row("web", 2, true, true)],
        "the placeholder m2 came back with is gone"
    );
}

impl T {
    fn ws_of(&self, h: WindowHandle) -> crate::WorkspaceId {
        self.r.wins[self.r.by_handle[&h]].ws
    }

    /// Tiled windows in `ws`, in tree order.
    fn tiles_in(&self, ws: crate::WorkspaceId) -> Vec<WindowHandle> {
        self.r
            .ws_windows(ws)
            .into_iter()
            .filter(|&id| self.r.wins[id].leaf.is_some())
            .map(|id| self.r.wins[id].w.handle)
            .collect()
    }

    fn desk_change_spread(&self) -> Option<bool> {
        self.out.iter().rev().find_map(|o| match o {
            Outcome::DeskChanged { spread, .. } => Some(*spread),
            _ => None,
        })
    }

    /// Bring a new window of `bundle` up at `x` (its app started if new).
    fn open(&mut self, bundle: &str, title: &str, x: f64) -> WindowHandle {
        let pid = self
            .r
            .apps
            .iter()
            .find_map(|(&pid, a)| (a.info.bundle_id.as_deref() == Some(bundle)).then_some(pid));
        let pid = match pid {
            Some(p) => p,
            None => self.fake().add_app(bundle, &bundle.replace("com.", "")),
        };
        let h = self
            .fake()
            .add_window(pid, title, r(x, 100.0, 300.0, 300.0));
        self.settle();
        h
    }
}

/// Three monitors, each with its first workspace split (the laptop's
/// two tiles, w1's three, w2's one) and a float on w1; `d` (on w1) has
/// the focus.
fn three_monitors_split(c: Config) -> (T, Vec<WindowHandle>) {
    let mut c = c;
    c.rules = vec![Rule {
        app_id: Some("com.float".into()),
        float: true,
        ..Rule::default()
    }];
    let (f, h) = fake_with(
        vec![mon("lap", 0.0), mon("w1", W), mon("w2", 2.0 * W)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 400.0),
            win("com.c", "c", W + 0.0),
            win("com.d", "d", W + 300.0),
            win("com.e", "e", W + 600.0),
            win("com.f", "f", 2.0 * W),
            win("com.float", "g", W + 100.0),
        ],
    );
    let mut t = start(f, c, None);
    t.focus(h[3]);
    t.out.clear();
    (t, h)
}

#[test]
fn three_monitors_folding_onto_a_laptop_leave_one_window_per_workspace() {
    // The user's undock: three monitors' split workspaces folded into
    // the laptop's, six tiles side by side on one small screen, and the
    // only way out was to close windows. Each tile now has a workspace
    // of its own; the focused one shows, filling the screen.
    let (mut t, h) = three_monitors_split(cfg());
    let lap = t.mon_id("lap");
    assert_eq!(
        t.tiles_in(t.ws_of(h[2])).len(),
        3,
        "w1's workspace is split"
    );
    t.replug(vec![mon("lap", 0.0)]);
    assert_eq!(t.desk_change_spread(), Some(true));
    let tiles = [h[0], h[1], h[2], h[3], h[4], h[5]];
    let mut seen = Vec::new();
    for &w in &tiles {
        let ws = t.ws_of(w);
        assert_eq!(t.tiles_in(ws), [w], "{w:?} is alone on its workspace");
        assert_eq!(t.r.ws_monitor(ws), lap);
        assert!(!seen.contains(&ws));
        seen.push(ws);
    }
    assert_eq!(t.r.model.visible_on(lap), Some(t.ws_of(h[3])), "d shows");
    assert_eq!(t.focused(), Some(h[3]));
    assert_eq!(t.frame(h[3]), r(0.0, 0.0, W, H), "and has the screen");
    let g = t.r.by_handle[&h[6]];
    assert_eq!(t.r.wins[g].w.kind, WindowKind::Floating, "the float stays");
    assert_eq!(t.r.wins.len(), 7, "nothing lost");
}

#[test]
fn more_tiles_than_workspaces_are_grouped_by_app_and_none_is_lost() {
    let mut c = cfg();
    c.workspaces.names = vec!["1".into(), "2".into(), "3".into()];
    let (f, h) = fake_with(
        vec![mon("lap", 0.0), mon("w1", W)],
        &[
            win("com.a", "a1", 0.0),
            win("com.b", "b1", 400.0),
            win("com.a", "a2", W),
            win("com.c", "c1", W + 300.0),
            win("com.d", "d1", W + 600.0),
        ],
    );
    let mut t = start(f, c, None);
    t.focus(h[0]);
    t.replug(vec![mon("lap", 0.0)]);
    let lap = t.mon_id("lap");
    assert_eq!(t.r.wins.len(), 5);
    for &w in &h {
        let id = t.r.by_handle[&w];
        assert!(t.r.wins[id].leaf.is_some(), "{w:?} is still a tile");
        assert_eq!(t.r.ws_monitor(t.ws_of(w)), lap);
    }
    assert_eq!(
        t.ws_of(h[0]),
        t.ws_of(h[2]),
        "an app's windows stay together"
    );
    let groups = [t.ws_of(h[0]), t.ws_of(h[1]), t.ws_of(h[3])];
    assert!(
        groups[0] != groups[1] && groups[1] != groups[2] && groups[0] != groups[2],
        "the first three apps get a workspace each"
    );
    assert_eq!(t.r.model.workspaces_on(lap).len(), 3);
    assert_eq!(t.r.model.visible_on(lap), Some(t.ws_of(h[0])));
}

#[test]
fn keep_moves_three_monitors_workspaces_over_whole() {
    // `keep`: no spread. Each monitor's workspace arrives as it was (no
    // two have the same name, so nothing merges); the one holding the
    // focused window is shown.
    let (mut t, h) = three_monitors_split(cfg_keep());
    t.replug(vec![mon("lap", 0.0)]);
    assert_eq!(t.desk_change_spread(), Some(false));
    let lap = t.mon_id("lap");
    assert_eq!(t.tiles_in(t.ws_of(h[0])), [h[0], h[1]], "the laptop's own");
    assert_eq!(t.tiles_in(t.ws_of(h[2])), [h[2], h[3], h[4]], "w1's, whole");
    assert_eq!(t.tiles_in(t.ws_of(h[5])), [h[5]], "w2's");
    for w in [h[0], h[2], h[5]] {
        assert_eq!(t.r.ws_monitor(t.ws_of(w)), lap);
    }
    assert_eq!(t.r.model.visible_on(lap), Some(t.ws_of(h[3])), "d's shows");
    let mut x = 0.0;
    for (i, &w) in h[2..5].iter().enumerate() {
        let f = t.frame(w);
        assert!(
            (f.x - x).abs() < 1.0 && (f.w - W / 3.0).abs() < 3.0,
            "{i}: a third of the laptop each: {f:?}"
        );
        x = f.x + f.w;
    }
    assert!(is_parked(&t.frame(h[0]), &[r(0.0, 0.0, W, H)]));
}

#[test]
fn a_saved_desk_puts_back_what_it_knows_and_spreads_the_rest() {
    // On the laptop alone a and b were arranged and the desk saved; at
    // the desk c, d and e were opened on the monitors. Unplugged, the
    // laptop's desk is restored: a and b in their slots, and the three
    // it never knew in free workspaces of their own, not piled in with a.
    let (f, h) = fake_with(
        vec![mon("lap", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let mut t = start(f, cfg(), None);
    t.focus(h[1]);
    t.ok("move-node-to-workspace 2");
    t.ok("workspace 1");
    let saved = t.r.snapshot();
    let laptop = saved.desk_id();
    t.replug(vec![mon("lap", 0.0), mon("w1", W), mon("w2", 2.0 * W)]);
    assert_eq!(t.desk_change_spread(), Some(false), "monitors arriving");
    let c = t.open("com.c", "c", W + 100.0);
    let d = t.open("com.d", "d", W + 500.0);
    let e = t.open("com.e", "e", 2.0 * W + 100.0);
    assert_eq!(t.ws_of(c), t.ws_of(d), "c and d split w1");
    t.focus(h[0]);
    t.r.set_desks(vec![saved.desk_info()]);
    t.out.clear();
    t.replug(vec![mon("lap", 0.0)]);
    let spread = t.desk_change_spread().expect("desk changed");
    assert!(spread);
    // What the daemon does with `Outcome::DeskChanged`.
    let out = t.r.restore_desk(saved, spread, t.now);
    t.out.extend(out);
    t.settle();
    assert_eq!(t.r.desk_id(), laptop);
    let lap = t.mon_id("lap");
    let name = |t: &T, w| t.r.ws_name(t.ws_of(w)).to_string();
    assert_eq!(name(&t, h[0]), "1", "a in its saved slot");
    assert_eq!(name(&t, h[1]), "2", "b in its saved slot");
    for w in [h[0], h[1], c, d, e] {
        assert_eq!(t.tiles_in(t.ws_of(w)), [w], "{w:?} alone");
        assert_eq!(t.r.ws_monitor(t.ws_of(w)), lap);
    }
    assert_eq!(t.visible_name("lap"), "1", "the saved desk's own workspace");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
}

#[test]
fn the_same_number_of_monitors_more_of_them_or_a_lock_spread_nothing() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 400.0),
            win("com.c", "c", W),
            win("com.d", "d", W + 400.0),
        ],
    );
    let split = |t: &T| {
        (
            t.tiles_in(t.ws_of(h[0])) == [h[0], h[1]],
            t.tiles_in(t.ws_of(h[2])) == [h[2], h[3]],
        )
    };
    assert_eq!(split(&t), (true, true));
    // A lock: no screens, then the same ones.
    t.replug(Vec::new());
    t.replug(vec![mon("m1", 0.0), mon("m2", W)]);
    assert_eq!(t.desk_change_spread(), None, "not a desk change");
    assert_eq!(split(&t), (true, true));
    // A resolution change.
    let mut wide = mon("m2", W);
    wide.frame.w = 1200.0;
    wide.visible.w = 1200.0;
    t.replug(vec![mon("m1", 0.0), wide]);
    assert_eq!(split(&t), (true, true));
    // One monitor swapped for another (a dock swap).
    t.replug(vec![mon("m1", 0.0), mon("m3", W)]);
    assert_eq!(t.desk_change_spread(), Some(false));
    assert_eq!(split(&t), (true, true));
    // One more.
    t.replug(vec![mon("m1", 0.0), mon("m3", W), mon("m4", 2.0 * W)]);
    assert_eq!(t.desk_change_spread(), Some(false));
    assert_eq!(split(&t), (true, true));
}

#[test]
fn desk_spread_gives_a_crowded_workspace_s_tiles_one_each() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 200.0),
            win("com.c", "c", 400.0),
            win("com.d", "d", 600.0),
        ],
    );
    t.focus(h[1]);
    let ws1 = t.ws_of(h[1]);
    assert_eq!(t.tiles_in(ws1).len(), 4);
    let resp = t.run("desk spread");
    assert!(resp.ok, "{}", resp.error);
    assert_eq!(
        resp.stdout,
        "spread 3 windows over this monitor's workspaces"
    );
    assert_eq!(t.tiles_in(ws1), [h[1]], "the focused one stays");
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H));
    let names: Vec<String> = [h[0], h[2], h[3]]
        .iter()
        .map(|&w| {
            assert_eq!(t.tiles_in(t.ws_of(w)), [w]);
            t.r.ws_name(t.ws_of(w)).to_string()
        })
        .collect();
    assert_eq!(names, ["2", "3", "4"]);
    let again = t.run("desk spread");
    assert!(again.ok && again.stdout.starts_with("nothing to spread"));
}

#[test]
fn monitors_arriving_one_at_a_time_are_one_desk_change() {
    // A dock lit its monitors a second apart, and each half-connected
    // set became a desk: filed, restored, and left behind as a file.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.c", "c", 300.0)],
    );
    let all = tatami_state::desk_id_of(&["m1", "m2", "m3"]);
    t.fake().set_screens(vec![mon("m1", 0.0), mon("m2", W)]);
    t.pump();
    t.elapse(Duration::from_millis(1200));
    assert_eq!(t.r.order.len(), 1, "nothing happens while screens change");
    t.fake()
        .set_screens(vec![mon("m1", 0.0), mon("m2", W), mon("m3", 2.0 * W)]);
    t.pump();
    t.elapse(Duration::from_millis(1200));
    assert_eq!(t.r.order.len(), 1, "the second change restarts the clock");
    t.elapse(Duration::from_millis(900));
    t.settle();
    assert_eq!(t.r.order.len(), 3);
    let changes: Vec<&Outcome> = t
        .out
        .iter()
        .filter(|o| matches!(o, Outcome::DeskChanged { .. }))
        .collect();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert!(matches!(changes[0], Outcome::DeskChanged { to, .. } if *to == all));
    assert_eq!(
        t.frame(h[0]).w,
        500.0,
        "the laptop's pair is still tiled there"
    );
}

#[test]
fn a_parked_window_cut_down_by_a_small_screen_is_not_stubborn() {
    // Undocked, a 1064pt-tall window parked on the laptop came back 950
    // tall: macOS fits a window to its screen. That was taken as the app
    // refusing, 950 became its minimum height, and nothing on the laptop
    // would split or resize again.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.fake().set_behaviour(
        h[0],
        Behaviour {
            max_size: Some(Size { w: W, h: H - 100.0 }),
            ..Behaviour::default()
        },
    );
    t.focus(h[0]);
    t.ok("workspace 2");
    t.settle();
    let id = t.r.by_handle[&h[0]];
    assert!(is_parked(&t.frame(h[0]), &[r(0.0, 0.0, W, H)]));
    assert_eq!(t.r.wins[id].w.stubborn, None);
}

#[test]
fn unplugging_a_monitor_files_the_desk_and_plugging_it_back_restores_it() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", 1200.0)],
    );
    let home = tatami_state::desk_id_of(&["m1", "m2"]);
    let work = tatami_state::desk_id_of(&["m1"]);
    assert_eq!(t.r.desk_id(), home);
    assert_eq!(t.r.desk_name(), "2 monitors: Display m1, Display m2");

    // Undock after a morning's work: the layout as it was, m2 included,
    // goes to the daemon.
    t.elapse(super::DESK_FILE_AFTER);
    t.replug(vec![mon("m1", 0.0)]);
    let filed = t
        .out
        .iter()
        .find_map(|o| match o {
            Outcome::DeskChanged {
                from, saved, to, ..
            } if from == &home && to == &work => saved.clone(),
            _ => None,
        })
        .expect("desk change filed");
    assert_eq!(filed.monitors.len(), 2);
    assert_eq!(filed.desk_id(), home);
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a keeps m1");
    assert_ne!(
        t.ws_of(h[1]),
        t.ws_of(h[0]),
        "c folded onto m1, on a workspace of its own"
    );
    t.out.clear();

    // Dock again: the daemon is told, and hands the filed layout back.
    t.replug(vec![mon("m1", 0.0), mon("m2", W)]);
    assert!(t.out.iter().any(|o| matches!(
        o,
        Outcome::DeskChanged { from, to, .. } if from == &work && to == &home
    )));
    t.calls();
    let out = t.r.restore_desk(*filed, false, t.now);
    t.out.extend(out);
    t.settle();
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a alone on m1 again");
    assert_eq!(t.frame(h[1]), r(W, 0.0, W, H), "c back on m2");
    assert!(
        !t.calls().iter().any(|c| matches!(c, FakeCall::Launch(_))),
        "a desk switch launches nothing"
    );
}

#[test]
fn a_desk_left_within_a_minute_is_not_filed_unless_it_has_a_file() {
    // The HDMI lead goes in a moment after the dock: the dock-only set
    // is a desk for a few seconds and used to be filed every time.
    let (mut t, _) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", 1200.0)],
    );
    let brief = tatami_state::desk_id_of(&["m1", "m2"]);
    t.replug(vec![mon("m1", 0.0), mon("m2", W), mon("m3", 2.0 * W)]);
    let saved = |t: &T| {
        t.out.iter().find_map(|o| match o {
            Outcome::DeskChanged { from, saved, .. } if from == &brief => Some(saved.is_some()),
            _ => None,
        })
    };
    assert_eq!(saved(&t), Some(false), "a brief desk is not filed");
    t.out.clear();
    // Back to it and away again at once: a desk the daemon has on file
    // is brought up to date regardless.
    t.r.set_desks(vec![tatami_state::DeskInfo {
        id: brief.clone(),
        name: String::new(),
        monitors: 2,
        saved_at: String::new(),
    }]);
    t.replug(vec![mon("m1", 0.0), mon("m2", W)]);
    t.replug(vec![mon("m1", 0.0)]);
    assert_eq!(saved(&t), Some(true), "a filed desk is refiled");
}

#[test]
fn a_desk_never_saved_gives_every_app_its_own_workspace() {
    // Unplugging to the laptop alone folds the other monitors' windows
    // onto it. With `new_window = "own"` each app then gets a workspace
    // to itself, its windows tiled together there, instead of every
    // window tiling into one; a desk that was saved is left to the
    // daemon to restore. (`fewer_monitors = "keep"`: the spread, the
    // default, gives every tile a workspace of its own whatever
    // `new_window` says.)
    let own = || {
        let mut c = cfg_own();
        c.desks.fewer_monitors = tatami_config::FewerMonitors::Keep;
        c
    };
    let wins = || {
        [
            win("com.a", "a", 0.0),
            win("com.b", "b1", W),
            win("com.b", "b2", W + 400.0),
            win("com.c", "c", W + 800.0),
        ]
    };
    let (f, h) = fake_with(vec![mon("m1", 0.0), mon("m2", W)], &wins());
    let mut t = start(f, own(), None);
    let m1 = t.mon_id("m1");
    t.focus(h[0]);
    t.replug(vec![mon("m1", 0.0)]);
    let ws = |t: &T, i: usize| t.r.wins[t.r.by_handle[&h[i]]].ws;
    assert_eq!(ws(&t, 1), ws(&t, 2), "both b windows share a workspace");
    assert!(
        ws(&t, 0) != ws(&t, 1) && ws(&t, 1) != ws(&t, 3) && ws(&t, 0) != ws(&t, 3),
        "one workspace per app"
    );
    assert_eq!(
        t.r.model.visible_on(m1),
        Some(ws(&t, 0)),
        "the focused app shows"
    );
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "and fills the laptop");
    let name = t.r.ws_name(ws(&t, 1)).to_string();
    t.ok(&format!("workspace {name}"));
    assert_eq!(
        t.frame(h[1]),
        r(0.0, 0.0, 500.0, H),
        "b's windows tile together"
    );
    assert_eq!(t.frame(h[2]), r(500.0, 0.0, 500.0, H));

    let (f, h) = fake_with(vec![mon("m1", 0.0), mon("m2", W)], &wins());
    let mut t = start(f, own(), None);
    t.r.set_desks(vec![tatami_state::DeskInfo {
        id: tatami_state::desk_id_of(&["m1"]),
        name: "1 monitor: Display m1".into(),
        monitors: 1,
        saved_at: String::new(),
    }]);
    t.replug(vec![mon("m1", 0.0)]);
    // A saved desk is only moved over; the daemon restores it.
    let ws = |t: &T, i: usize| t.r.wins[t.r.by_handle[&h[i]]].ws;
    assert_ne!(ws(&t, 1), ws(&t, 2), "b's windows not regrouped");
    assert_eq!(t.tiles_in(ws(&t, 0)), [h[0]], "nothing merged into a's");
}

#[test]
fn a_desk_restore_drops_slots_for_apps_that_are_gone_at_once() {
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut saved = t.r.snapshot();
    // A second window, of an app that is not running, beside `a`.
    let SavedNode::Container { children, .. } = &mut saved.monitors[0].workspaces[0].root else {
        panic!("root is a container");
    };
    let mut ghost = children[0].clone();
    if let SavedNode::Window { window, .. } = &mut ghost {
        window.bundle_id = Some("com.gone".into());
        window.app = "Gone".into();
        window.pid = None;
        window.cg_id = None;
    }
    children.push(ghost);
    let out = t.r.restore_desk(saved, false, t.now);
    t.out.extend(out);
    t.settle();
    assert!(!t.calls().iter().any(|c| matches!(c, FakeCall::Launch(_))));
    assert!(t.r.restore.is_none(), "nothing waited for");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a has the screen again");
}

#[test]
fn the_menu_lists_profiles_desks_first_with_the_present_one_checked() {
    let (mut t, _h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let menu = t.r.menu_items();
    assert!(menu.iter().any(|m| m.title == "Profiles"));
    assert!(
        menu.iter().any(|m| m.command == ["profile", "save-as"]),
        "Save profile… is always offered"
    );
    assert!(
        !menu.iter().any(|m| m.title == "Delete profile"),
        "nothing to delete yet"
    );
    t.r.set_profiles(vec!["work".into()]);
    let menu = t.r.menu_items();
    assert!(
        menu.iter()
            .any(|m| m.command == ["profile", "restore", "work"])
    );
    let del = menu.iter().find(|m| m.title == "Delete profile").unwrap();
    assert_eq!(del.children[0].command, ["profile", "delete", "work"]);
    // The automatic ones: in a submenu of their own, by time, and never
    // offered for deletion beside the ones the user named.
    t.r.set_profiles(vec![
        "work".into(),
        "auto/2026-12-04-2030".into(),
        "auto/2026-12-04-2015".into(),
    ]);
    let menu = t.r.menu_items();
    let auto = menu.iter().find(|m| m.title == "Automatic").unwrap();
    assert_eq!(auto.children.len(), 2);
    assert_eq!(auto.children[0].title, "automatic, 2026-12-04 20:30 UTC");
    assert_eq!(
        auto.children[0].command,
        ["profile", "restore", "auto/2026-12-04-2030"]
    );
    let del = menu.iter().find(|m| m.title == "Delete profile").unwrap();
    assert_eq!(del.children.len(), 1);
    assert!(
        !menu
            .iter()
            .any(|m| m.command == ["profile", "restore", "auto/2026-12-04-2015"]),
        "not among the named ones"
    );
    // "Save profile…" asks for the name on the sheet; typed keys are the
    // name, Enter saves under it, and the sheet goes away.
    t.ok("profile save-as");
    assert!(t.r.prompt.is_some());
    let down = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    for k in [13, 31, 15, 40] {
        assert_eq!(t.key(down(k)), KeyDisposition::Swallow); // w o r k
    }
    assert_eq!(t.r.prompt.as_ref().unwrap().text, "work");
    assert_eq!(t.key(down(36)), KeyDisposition::Swallow); // Enter
    t.drain();
    assert!(t.r.prompt.is_none());
    assert!(t.out.iter().any(|o| matches!(
        o,
        Outcome::Profile(tatami_protocol::ProfileCmd::Save(Some(n))) if n == "work"
    )));
    // Esc drops it without a save.
    t.out.clear();
    t.ok("profile save-as");
    assert_eq!(t.key(down(13)), KeyDisposition::Swallow);
    assert_eq!(t.key(down(53)), KeyDisposition::Swallow); // Esc
    t.drain();
    assert!(t.r.prompt.is_none());
    assert!(!t.out.iter().any(|o| matches!(o, Outcome::Profile(_))));
    let here = t.r.desk_id();
    t.r.set_desks(vec![
        tatami_state::DeskInfo {
            id: here.clone(),
            name: "1 monitor: Display m1".into(),
            monitors: 1,
            saved_at: String::new(),
        },
        tatami_state::DeskInfo {
            id: "0123456789abcdef".into(),
            name: "3 monitors: A, B, C".into(),
            monitors: 3,
            saved_at: String::new(),
        },
    ]);
    // Desks switch by themselves; the menu lists only named profiles.
    let menu = t.r.menu_items();
    assert!(
        !menu
            .iter()
            .any(|m| m.command.first().map(String::as_str) == Some("desk")),
        "no desk rows in the menu"
    );
    let args: Vec<String> = vec!["desk".into(), "list".into()];
    let (resp, out) = t.r.handle_request(&args, t.now);
    assert!(resp.ok && out.contains(&Outcome::Desk(tatami_protocol::DeskCmd::List)));
}

#[test]
fn list_windows_json_returns_data() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[1]);
    let resp = t.run("list-windows --json");
    assert!(resp.ok);
    let rows = resp.data.expect("json data");
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["handle"], h[1].0);
    assert_eq!(rows[1]["focused"], true);
    assert_eq!(rows[0]["workspace"], "1");
    let text = t.run("list-windows").stdout;
    assert!(text.lines().next().unwrap().contains("ws=1"), "{text}");
}

#[test]
fn requests_ping_quit_exec_and_daemon_words() {
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let ping = t.run("ping");
    assert!(ping.stdout.starts_with("pong: tatamid"), "{}", ping.stdout);
    assert_eq!(ping.data.unwrap()["windows"], 1);
    let args = |s: &str| -> Vec<String> { s.split_whitespace().map(String::from).collect() };
    let (resp, out) = t.r.handle_request(&args("quit"), t.now);
    assert!(resp.ok && out.contains(&Outcome::Exit));
    // `hot-swap` is the daemon's to do; the reactor only asks, and the
    // menu offers it.
    let (resp, out) = t.r.handle_request(&args("hot-swap"), t.now);
    assert!(resp.ok && out.contains(&Outcome::HotSwap), "{resp:?}");
    // `edit-config` carries the configured editor; `start-at-login toggle`
    // asks for the opposite of what the daemon last reported, and the
    // menu shows the daemon's word.
    let (resp, out) = t.r.handle_request(&args("edit-config"), t.now);
    assert!(
        resp.ok && out.contains(&Outcome::EditConfig(String::new())),
        "{resp:?}"
    );
    let (resp, out) = t.r.handle_request(&args("start-at-login"), t.now);
    assert!(
        resp.ok && out.contains(&Outcome::StartAtLogin(true)),
        "{resp:?}"
    );
    assert!(!t.r.start_at_login(), "only the daemon flips it");
    t.r.set_start_at_login(true);
    let login =
        t.r.menu_items()
            .into_iter()
            .find(|m| m.command == ["start-at-login", "toggle"])
            .unwrap();
    assert!(login.checked);
    let (_, out) = t.r.handle_request(&args("start-at-login"), t.now);
    assert!(out.contains(&Outcome::StartAtLogin(false)));
    assert!(
        t.r.menu_items().iter().any(|m| m.command == ["hot-swap"]),
        "menu offers the swap"
    );
    let (_, out) =
        t.r.handle_request(&args("exec-and-forget open -a Mail"), t.now);
    assert!(out.contains(&Outcome::Exec("open -a Mail".into())));
    let (_, out) = t.r.handle_request(&args("reload-config"), t.now);
    assert!(out.contains(&Outcome::ReloadConfig));
    let (resp, out) = t.r.handle_request(&args("profile save"), t.now);
    assert!(resp.ok, "{resp:?}");
    assert!(out.contains(&Outcome::Profile(tatami_protocol::ProfileCmd::Save(None))));
    let (resp, _) = t.r.handle_request(&args("frobnicate"), t.now);
    assert!(!resp.ok);
    let (res, _) = t.r.run_actions(
        &[
            tatami_protocol::Action::Version,
            tatami_protocol::Action::Ping,
        ],
        t.now,
    );
    assert!(
        res.as_ref()
            .unwrap()
            .starts_with(&format!("{}\npong", tatami_protocol::VERSION)),
        "{res:?}"
    );
}

#[test]
fn trust_loss_resets_key_state() {
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[]);
    t.key(down(K_W, alt()));
    t.drain();
    assert_eq!(t.r.keys.mode(), Some("workspaces"));
    t.event(PlatformEvent::TrustChanged(false));
    assert_eq!(t.r.keys.mode(), None);
    assert!(!t.r.trusted());
}

#[test]
fn leaf_bookkeeping_survives_a_busy_session() {
    let (mut t, h) = three_with_nested();
    t.ok("move-node-to-workspace 2");
    t.ok("workspace 2");
    t.ok("move-node-to-workspace 1 --focus-follows-window");
    t.focus(h[0]);
    t.ok("layout floating");
    t.ok("layout tiling");
    for (id, m) in &t.r.wins {
        if let Some(l) = m.leaf {
            assert!(matches!(
                t.r.tree.node(l).kind,
                NodeKind::Leaf(Leaf::Window(w)) if w == id
            ));
        }
    }
    let windows: usize =
        t.r.workspaces
            .values()
            .map(|w| t.r.tree.leaves(w.root).len())
            .sum();
    assert_eq!(windows, 3);
}

#[test]
fn move_workspace_to_monitor_carries_it_whole() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", 1200.0)],
    );
    t.focus(h[0]);
    t.ok("move-workspace-to-monitor next");
    assert_eq!(t.frame(h[0]), r(W, 0.0, W, H), "1 shows on m2, whole");
    let mons = [r(0.0, 0.0, W, H), r(W, 0.0, W, H)];
    assert!(is_parked(&t.frame(h[1]), &mons), "m2's 2 is hidden there");
    assert_ne!(t.ws_of(h[0]), t.ws_of(h[1]), "nothing merged");
    let m1 = t.mon_id("m1");
    let fresh = t.r.model.visible_on(m1).unwrap();
    assert_eq!(t.visible_name("m1"), "3", "m1 gets the first free name");
    assert!(t.r.tree.children(t.r.workspaces[fresh].root).is_empty());
    assert_eq!(t.r.focused_monitor, t.mon_id("m2"));
}

#[test]
fn alt_w_and_an_arrow_moves_the_shown_workspace_to_the_monitor_that_way() {
    // m1 with m2 to its right and m3 below it.
    let below = MonitorInfo {
        frame: r(0.0, H, W, H),
        visible: r(0.0, H, W, H),
        ..mon("m3", 0.0)
    };
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W), below],
        &[win("com.a", "a", 0.0), win("com.b", "b", 300.0)],
    );
    t.focus(h[0]);
    let one = t.ws_of(h[0]);
    let press = |t: &mut T, code: u16, mods: Mods| {
        t.key(RawKeyEvent::Flags { mods: alt() });
        assert_eq!(t.key(down(K_W, alt())), KeyDisposition::Swallow);
        t.drain();
        assert_eq!(t.key(down(code, mods)), KeyDisposition::Swallow);
        t.drain();
        t.settle();
        assert_eq!(t.r.keys.mode(), None, "one-shot");
    };
    const LEFT: u16 = 123;
    const RIGHT: u16 = 124;
    const DOWN: u16 = 125;
    const UP: u16 = 126;
    // Alt still held or let go, the arrow is the mode's.
    for (code, mods, to) in [
        (RIGHT, Mods::default(), "m2"),
        (LEFT, alt(), "m1"),
        (DOWN, Mods::default(), "m3"),
        (UP, Mods::default(), "m1"),
    ] {
        press(&mut t, code, mods);
        let m = t.mon_id(to);
        assert_eq!(t.r.ws_monitor(one), m, "to {to}");
        assert_eq!(t.r.model.visible_on(m), Some(one), "shown on {to}");
        assert_eq!(t.tiles_in(one), [h[0], h[1]], "whole");
        assert_eq!(t.r.focused_monitor, m, "focus goes along");
    }
    let f = t.frame(h[0]);
    assert_eq!((f.x, f.y), (0.0, 0.0), "laid out on m1 again");
    // `m` is still the next monitor in the list (m3, below, comes before
    // m2: left to right, then top to bottom).
    press(&mut t, 0x2E, Mods::default());
    assert_eq!(t.r.ws_monitor(one), t.r.order[1]);
    assert_eq!(t.r.order[1], t.mon_id("m3"));
}

#[test]
fn native_fullscreen_leaves_the_tree_until_it_exits() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.fake()
        .set_native_fullscreen(h[0], true, r(0.0, 0.0, W, H));
    t.settle();
    let id = t.r.by_handle[&h[0]];
    assert_eq!(t.r.wins[id].w.kind, WindowKind::NativeFullscreen);
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "left alone");
    t.fake()
        .set_native_fullscreen(h[0], false, r(100.0, 100.0, 300.0, 300.0));
    t.settle();
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Tiled);
    assert_eq!(t.order().len(), 2);
    assert_eq!(t.frame(h[1]).w, 500.0);
}

#[test]
fn flip_pairs_the_focused_window_with_its_neighbour_and_back() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 300.0),
            win("com.c", "c", 600.0),
        ],
    );
    t.focus(h[1]);
    t.ok("flip");
    let (a, b, c) = (t.frame(h[0]), t.frame(h[1]), t.frame(h[2]));
    assert_eq!(a.x, 0.0, "the untouched neighbour keeps its column");
    assert_eq!(b.x, c.x, "b and c share a column");
    assert!(b.y < c.y && b.h < H, "b is stacked above c");
    t.ok("flip");
    let (b, c) = (t.frame(h[1]), t.frame(h[2]));
    assert_eq!(b.y, c.y, "back side by side");
    assert!(
        b.x < c.x && (b.h - H).abs() < 1.0,
        "the pair merged into the row again"
    );
}

/// The user's 1920-wide monitor: four apps whose minimum widths add up to
/// more than the screen. Repeated `flip` must keep every window on the
/// monitor and must not thrash (bounded writes per flip).
#[test]
fn repeated_flip_with_min_width_windows_stays_on_screen_and_settles() {
    let m = MonitorInfo {
        uuid: "wide".into(),
        name: "wide".into(),
        frame: Rect::new(0.0, 0.0, 1920.0, 1080.0),
        visible: Rect::new(0.0, 0.0, 1920.0, 1080.0),
        is_main: true,
        builtin: false,
    };
    let (f, h) = fake_with(
        vec![m.clone()],
        &[
            win("com.bruno", "Bruno", 0.0),
            win("com.chrome", "Chrome", 480.0),
            win("com.claude", "Claude", 960.0),
            win("com.finder", "Finder", 1440.0),
        ],
    );
    for (i, w) in [700.0, 500.0, 600.0, 485.0].into_iter().enumerate() {
        f.set_behaviour(
            h[i],
            Behaviour {
                min_size: Some(Size { w, h: 0.0 }),
                ..Behaviour::default()
            },
        );
    }
    let mut t = start_logged(f, cfg(), None);
    t.calls();
    t.focus(h[1]);
    t.calls();
    for round in 0..6 {
        t.ok("flip");
        let calls = t.calls();
        let writes: Vec<usize> = h.iter().map(|&w| set_frames(&calls, w).len()).collect();
        let frames: Vec<Rect> = h.iter().map(|&w| t.frame(w)).collect();
        eprintln!("flip {round}: writes {writes:?}");
        for (w, r) in frames.iter().enumerate() {
            eprintln!("   {w}: {:.0},{:.0} {:.0}x{:.0}", r.x, r.y, r.w, r.h);
            assert!(
                r.x >= -1.0 && r.y >= -1.0 && r.right() <= 1921.0 && r.bottom() <= 1081.0,
                "flip {round}: window {w} off screen: {r:?}"
            );
        }
        assert!(
            writes.iter().all(|&n| n <= 3),
            "flip {round}: thrash {writes:?}"
        );
    }
}

#[test]
fn flip_twice_is_a_round_trip_for_the_weights() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 250.0),
            win("com.c", "c", 500.0),
            win("com.d", "d", 750.0),
        ],
    );
    t.focus(h[1]);
    t.ok("flip");
    let (a, b, d) = (t.frame(h[0]).w, t.frame(h[1]).w, t.frame(h[3]).w);
    assert!(
        (b - a).abs() <= 1.0 && (a - d).abs() <= 1.0,
        "the pair takes one ordinary column: {a} {b} {d}"
    );
    t.ok("flip");
    let ws: Vec<f64> = h.iter().map(|&w| t.frame(w).w).collect();
    assert!(
        ws.iter().all(|&w| (w - ws[0]).abs() <= 1.0),
        "equal columns again: {ws:?}"
    );
    assert!(ws[0] >= 249.0, "{ws:?}");
}

#[test]
fn a_rule_floated_window_floats_instead_of_being_tiled() {
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.apple.systempreferences", "Settings", 300.0),
        ],
    );
    let mut t = start(f, cfg(), None);
    t.ok("list-windows");
    assert_eq!(t.r.wins[t.r.by_handle[&h[1]]].w.kind, WindowKind::Floating);
    assert_eq!(t.frame(h[0]).w, W, "the tiled window has the whole monitor");
}

#[test]
fn dragging_a_tile_onto_another_monitor_moves_it_there() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 300.0)],
    );
    // The user drags `b` so its centre lands on the second monitor.
    t.fake()
        .user_set_frame(h[1], Rect::new(W + 100.0, 50.0, 400.0, 300.0));
    t.settle();
    let b = t.r.wins[t.r.by_handle[&h[1]]].ws;
    let m2 =
        t.r.monitors
            .iter()
            .find(|(_, m)| m.info.uuid == "m2")
            .map(|(i, _)| i)
            .unwrap();
    assert_eq!(t.r.ws_monitor(b), m2, "b now lives on the second monitor");
    assert_eq!(t.frame(h[0]).w, W, "a has the first monitor to itself");
    assert_eq!(t.frame(h[1]), Rect::new(W, 0.0, W, H), "b fills the second");
}

#[test]
fn dragging_a_tile_over_a_sibling_swaps_them() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    let a_before = t.frame(h[0]);
    // Drop `a` over `b`'s half.
    t.fake()
        .user_set_frame(h[0], Rect::new(600.0, 100.0, 300.0, 300.0));
    t.settle();
    assert_eq!(t.frame(h[1]), a_before, "b took a's slot");
    assert_eq!(t.frame(h[0]).x, W / 2.0, "a took b's slot");
}

#[test]
fn restore_keeps_a_rule_floated_window_floating_even_from_a_tiled_slot() {
    // Saved while Settings was still tiled next to the terminal.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[
            win("com.term", "shell", 0.0),
            win("com.apple.systempreferences", "General", 500.0),
        ],
    );
    let saved = saved_two(
        saved_win("com.term", "shell"),
        saved_win("com.apple.systempreferences", "General"),
    );
    let mut t = start(f, cfg(), Some(saved));
    let settings = t.r.by_handle[&h[1]];
    assert_eq!(
        t.r.wins[settings].w.kind,
        WindowKind::Floating,
        "the built-in rule wins over the saved slot"
    );
    assert_eq!(
        t.frame(h[0]),
        r(0.0, 0.0, W, H),
        "the terminal has the monitor to itself"
    );
    assert!(t.r.restore.is_none(), "no placeholder left waiting");
}

#[test]
fn a_window_saved_floating_comes_back_tiled_unless_it_floats_now() {
    // A desk filed before 1.0 had every window floating on a launch-time
    // answer; restoring it re-floated the whole desk at work. A file
    // from before 3.2 does not say whether a float was settled
    // (`stays`), so it keeps this rule.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.term", "shell", 0.0), win("com.b", "b", 500.0)],
    );
    let mut saved = saved_two(saved_win("com.term", "shell"), saved_win("com.x", "x"));
    let ws = &mut saved.monitors[0].workspaces[0];
    if let SavedNode::Container { children, .. } = &mut ws.root {
        children.pop();
    }
    ws.floating.push(tatami_state::SavedFloating {
        window: saved_win("com.b", "b"),
        frame: r(100.0, 100.0, 300.0, 300.0),
        stays: false,
    });
    let mut t = start(f, cfg(), Some(saved));
    t.settle();
    let b = t.r.by_handle[&h[1]];
    assert_eq!(t.r.wins[b].w.kind, WindowKind::Tiled);
    assert_eq!(t.frame(h[0]).w, 500.0);
    assert_eq!(t.frame(h[1]).w, 500.0);
}

/// Tailscale's window as the home Mac had it: floated on its own word at
/// launch, then, a day later, an ordinary resizable window.
fn floated_then_ordinary() -> (FakePlatform, Vec<WindowHandle>) {
    let f = FakePlatform::new(vec![mon("m1", 0.0)]);
    let a = f.add_app("com.term", "term");
    let ts = f.add_app("io.tailscale.ipn.macsys", "Tailscale");
    let term = f.add_window(a, "shell", r(0.0, 0.0, 300.0, 300.0));
    let dialog = Shape {
        resizable: false,
        modal: false,
        zoomable: Some(false),
    };
    let tw = f.add_window_with(ts, "", r(500.0, 100.0, 300.0, 200.0), dialog);
    f.take_events();
    (f, vec![term, tw])
}

#[test]
fn a_floating_window_stays_floating_across_a_hot_swap_and_a_restart() {
    // Tailscale at home: it floated under 3.1.1 (it called itself a
    // dialog at launch). A day later the hot swap to 3.1.2 asked it again,
    // it said it was an ordinary window, and the restore tiled it: its own
    // workspace, stretched over a monitor it could not fill. What a window
    // is must cross a swap and a restart.
    let (f, h) = floated_then_ordinary();
    let mut t = start(f, cfg(), None);
    let id = t.r.by_handle[&h[1]];
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Floating);
    // The recheck ends with it still a dialog: its float is settled.
    for _ in 0..5 {
        t.elapse(super::APP_SCAN_EVERY);
        t.settle();
    }
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Floating);
    let float_at = t.frame(h[1]);
    let saved = t.r.snapshot();
    assert!(saved.monitors[0].workspaces[0].floating[0].stays);
    // A day later it is an ordinary window. The swap's manifest is this
    // snapshot (`handoff`), a restart's is `state.json`; both arrive here
    // with the same windows still open (same pids and window ids).
    for (launch, how) in [(false, "hot swap"), (true, "restart")] {
        let (f, h2) = floated_then_ordinary();
        assert_eq!(h2, h);
        f.set_shape(h[1], Shape::document());
        f.move_silently(h[1], float_at);
        let now = t.now;
        f.set_now(now);
        let mut t2 = T {
            r: Reactor::new_with(f, cfg(), Some(saved.clone()), now, launch),
            now,
            out: Vec::new(),
        };
        t2.settle();
        let id = t2.r.by_handle[&h[1]];
        assert_eq!(
            t2.r.wins[id].w.kind,
            WindowKind::Floating,
            "{how}: still floating"
        );
        assert_eq!(t2.frame(h[1]), float_at, "{how}: where it floated");
        assert_eq!(
            t2.frame(h[0]),
            r(0.0, 0.0, W, H),
            "{how}: the tile has the monitor"
        );
        // And no recheck tiles it later.
        for _ in 0..5 {
            t2.elapse(super::APP_SCAN_EVERY);
            t2.settle();
        }
        assert_eq!(t2.r.wins[id].w.kind, WindowKind::Floating, "{how}: settled");
    }
}

#[test]
fn a_frame_that_cannot_be_read_during_verify_is_asked_for_again() {
    // Bruno at work: its unpark write was ignored and the read that
    // should have caught it answered nothing. The expectation stayed,
    // every later layout thought the unpark had been asked for, and the
    // window stayed parked until the daemon restarted.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[0]);
    t.ok("workspace 2");
    assert!(is_parked(&t.frame(h[1]), &[r(0.0, 0.0, W, H)]));
    t.fake().set_behaviour(
        h[1],
        Behaviour {
            ignore_frames: true,
            unreadable_frames: 1,
            ..Behaviour::default()
        },
    );
    t.ok("workspace 1");
    assert!(
        is_parked(&t.frame(h[1]), &[r(0.0, 0.0, W, H)]),
        "the unpark was lost"
    );
    t.fake().set_behaviour(h[1], Behaviour::default());
    t.ok("balance-sizes");
    assert_eq!(
        t.frame(h[1]),
        r(500.0, 0.0, 500.0, H),
        "the next layout writes again"
    );
}

#[test]
fn a_relaunched_app_leaves_no_ghost_behind() {
    // plyterm at work: quit and relaunched before the workspace reported
    // the quit. The dead pid stayed in the app list and its window as a
    // tile, so the new window tiled beside a ghost at half width.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    let old_pid = t.r.wins[t.r.by_handle[&h[1]]].w.pid;
    t.fake().kill_app(old_pid);
    let pid = t.fake().add_app("com.b", "B");
    let n = t
        .fake()
        .add_window(pid, "b again", r(10.0, 10.0, 100.0, 100.0));
    t.settle();
    assert!(!t.r.by_handle.contains_key(&h[1]), "the ghost is gone");
    assert!(!t.r.apps.contains_key(&old_pid), "and so is its pid");
    assert_eq!(t.frame(h[0]).w, 500.0);
    assert_eq!(
        t.frame(n).w,
        500.0,
        "the new window has b's half, not a third"
    );
}

#[test]
fn a_dead_app_is_swept_on_the_periodic_rescan() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    let pid = t.r.wins[t.r.by_handle[&h[1]]].w.pid;
    t.fake().kill_app(pid);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert!(!t.r.by_handle.contains_key(&h[1]));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a has the monitor again");
}

#[test]
fn a_window_the_window_server_no_longer_has_is_forgotten_on_the_rescan() {
    // Chromium (Chrome, Bruno, every Electron app) closes a window
    // without the destroy notification often enough that a tile stayed
    // for a window that was not there. The window server knows.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    t.fake().vanish_window(h[1]);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert!(!t.r.by_handle.contains_key(&h[1]), "b is gone");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a has the monitor");
}

#[test]
fn a_window_list_with_none_of_ours_is_not_believed() {
    // Should the window server ever answer without our windows in it,
    // forgetting them all is the one thing worse than a ghost.
    let mut c = cfg();
    c.rules.push(Rule {
        app_id: Some("com.x".into()),
        ignore: true,
        ..Rule::default()
    });
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    let x = f.add_app("com.x", "X");
    f.add_window(x, "not ours", r(0.0, 0.0, 100.0, 100.0));
    let mut t = start(f, c, None);
    t.fake().vanish_window(h[0]);
    t.fake().vanish_window(h[1]);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert!(t.r.by_handle.contains_key(&h[0]) && t.r.by_handle.contains_key(&h[1]));
}

#[test]
fn a_window_that_calls_itself_a_dialog_floats() {
    // An Outlook reminder and a permissions prompt at work: standard
    // windows by subrole, fixed-size with the zoom button disabled, or
    // modal. Tiled, each took a pane and pushed the layout around.
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let pid = t.fake().add_app("com.outlook", "Outlook");
    let fixed = Shape {
        resizable: false,
        modal: false,
        zoomable: Some(false),
    };
    let reminder =
        t.fake()
            .add_window_with(pid, "1 Reminder", r(300.0, 300.0, 400.0, 200.0), fixed);
    let modal = Shape {
        modal: true,
        ..Shape::document()
    };
    let prompt =
        t.fake()
            .add_window_with(pid, "Allow access?", r(350.0, 350.0, 300.0, 150.0), modal);
    t.settle();
    for w in [reminder, prompt] {
        assert_eq!(t.r.wins[t.r.by_handle[&w]].w.kind, WindowKind::Floating);
    }
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a keeps the monitor");
    // Silence is not a word: an app still launching answers nothing
    // about its buttons and its window is a tile.
    let mute = Shape {
        resizable: false,
        modal: false,
        zoomable: None,
    };
    let main = t
        .fake()
        .add_window_with(pid, "Inbox", r(10.0, 10.0, 100.0, 100.0), mute);
    t.settle();
    assert_eq!(t.r.wins[t.r.by_handle[&main]].w.kind, WindowKind::Tiled);
    assert_eq!(t.frame(h[0]).w, 500.0, "and shares the monitor");
}

#[test]
fn a_window_floated_on_its_word_tiles_once_it_says_otherwise() {
    // The main window of an app still launching can describe itself as
    // a dialog; it is asked again and tiled when the description changes,
    // but only for SHAPE_RECHECK_FOR, so a real dialog is not pestered.
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let pid = t.fake().add_app("com.b", "B");
    let fixed = Shape {
        resizable: false,
        modal: false,
        zoomable: Some(false),
    };
    let b = t
        .fake()
        .add_window_with(pid, "b", r(300.0, 300.0, 400.0, 200.0), fixed);
    t.settle();
    assert_eq!(t.r.wins[t.r.by_handle[&b]].w.kind, WindowKind::Floating);
    t.fake().set_shape(b, Shape::document());
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.r.wins[t.r.by_handle[&b]].w.kind, WindowKind::Tiled);
    assert_eq!(t.frame(h[0]).w, 500.0, "a and b share the monitor");
    // Past the window, a change of word changes nothing.
    let c = t
        .fake()
        .add_window_with(pid, "c", r(300.0, 300.0, 400.0, 200.0), fixed);
    t.settle();
    t.elapse(super::SHAPE_RECHECK_FOR);
    t.fake().set_shape(c, Shape::document());
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.r.wins[t.r.by_handle[&c]].w.kind, WindowKind::Floating);
}

#[test]
fn picture_in_picture_floats_whatever_the_browser() {
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let pid = t.fake().add_app("com.brave.Browser", "Brave");
    let pip = t
        .fake()
        .add_window(pid, "Picture in Picture", r(600.0, 500.0, 320.0, 180.0));
    t.settle();
    let id = t.r.by_handle[&pip];
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Floating);
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a keeps the monitor");
}

#[test]
fn a_write_answered_no_window_keeps_the_window_and_tries_again() {
    // Around a lock every live window's element is invalid for a moment,
    // and a layout that ran then took each failed write as the window
    // gone: it came back unmanaged behind another workspace, the keys
    // dead to it. An error from a write of ours is not proof of anything.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    t.fake().set_behaviour(
        h[1],
        Behaviour {
            invalid: 2,
            ..Behaviour::default()
        },
    );
    t.focus(h[0]);
    t.ok("resize width +100");
    assert!(t.r.by_handle.contains_key(&h[1]), "b is still managed");
    assert_eq!(t.frame(h[0]).w, 600.0);
    assert_eq!(t.frame(h[1]).w, 500.0, "b has not moved yet");
    t.elapse(super::ERROR_RETRY[1]);
    t.settle();
    assert_eq!(
        t.frame(h[1]),
        r(600.0, 0.0, 400.0, H),
        "and lands once its element answers again"
    );
}

#[test]
fn a_lock_and_unlock_is_not_a_screen_change() {
    // macOS reports screen changes around a lock: no screens, then the
    // same ones as before. Each ran a full layout while every element
    // was still invalid, and filed the desk again. Nothing changed, so
    // nothing is done.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    f.set_behaviour(
        h[1],
        Behaviour {
            ignore_frames: true,
            ..Behaviour::default()
        },
    );
    let mut t = start(f, cfg(), None);
    // b's slot is asked for again by a sweep or two before it is given
    // up on (`SLOT_TRIES`); that is not the lock's doing.
    for _ in 0..2 {
        t.elapse(super::APP_SCAN_EVERY);
        t.settle();
    }
    t.calls();
    t.out.clear();
    t.replug(vec![]);
    t.replug(vec![mon("m1", 0.0), mon("m2", W)]);
    assert!(
        !t.calls()
            .iter()
            .any(|c| matches!(c, FakeCall::SetFrame { .. })),
        "no layout ran"
    );
    assert!(
        !t.out.iter().any(|o| matches!(
            o,
            Outcome::Broadcast(IpcEvent::MonitorsChanged { .. }) | Outcome::Dirty
        )),
        "nothing announced or saved: {:?}",
        t.out
    );
    // A monitor that really left is still acted on.
    t.replug(vec![mon("m1", 0.0)]);
    assert_eq!(t.r.order.len(), 1);
}

/// What the reactor logs while `f` runs, at info and above.
fn log_of(f: impl FnOnce()) -> String {
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let buf = Buf::default();
    let sink = buf.clone();
    let sub = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(move || sink.clone())
        .finish();
    // See the_log_names_apps_by_bundle_and_never_carries_titles_or_typing.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    tracing::subscriber::with_default(sub, f);
    String::from_utf8(buf.0.lock().unwrap().clone()).unwrap()
}

fn session(t: &mut T, ev: crate::platform::SessionEvent) {
    t.event(PlatformEvent::Session(ev));
}

#[test]
fn a_lock_holds_screens_and_focus_and_puts_back_what_was_shown() {
    // The owner's desk after an unlock: Teams in front with Chrome
    // behind it. During the lock macOS reported no screens, then the
    // same ones, and apps raised their own windows; a raised window on
    // a hidden workspace switched that workspace in.
    use crate::platform::{Platform as _, SessionEvent as S};
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.google.Chrome", "page", 0.0),
            win("com.microsoft.teams2", "chat", 400.0),
            win("com.bruno", "api", W),
        ],
    );
    let mut t = start(f, cfg(), None);
    t.focus(h[1]);
    t.ok("move-node-to-workspace --create teams");
    t.fake().raise(h[0]).unwrap();
    t.pump();
    t.settle();
    let teams = t.ws_of(h[1]);
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.focused(), Some(h[0]));
    let mons = [r(0.0, 0.0, W, H), r(W, 0.0, W, H)];
    let log = log_of(|| {
        session(&mut t, S::ScreensSleep);
        session(&mut t, S::Locked);
        assert!(t.r.session_held());
        t.fake().take_calls();
        // No screens, then the same: remembered, not acted on.
        t.replug(Vec::new());
        assert_eq!(t.r.order.len(), 2, "nothing acted on");
        // Teams raises its window as the session comes back.
        t.fake().raise(h[1]).unwrap();
        t.pump();
        t.settle();
        assert_eq!(t.visible_name("m1"), "1", "no switch while locked");
        session(&mut t, S::ScreensWake);
        session(&mut t, S::Unlocked);
        t.replug(vec![mon("m1", 0.0), mon("m2", W)]);
        assert!(t.r.session_held(), "still settling");
        t.focus(h[1]);
        assert_eq!(t.visible_name("m1"), "1", "no switch while settling");
        assert!(
            !t.calls()
                .iter()
                .any(|c| matches!(c, FakeCall::SetFrame { .. })),
            "no layout while held"
        );
        t.elapse(super::SESSION_SETTLE);
        t.settle();
    });
    assert!(!t.r.session_held());
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.visible_name("m2"), "2");
    assert_eq!(t.ws_of(h[1]), teams, "Teams stays on its own workspace");
    assert!(is_parked(&t.frame(h[1]), &mons), "and hidden");
    assert_eq!(t.focused(), Some(h[0]), "Chrome has the focus back");
    assert_eq!(t.fake().focused_window(), Some(h[0]), "and is in front");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    assert_eq!(t.r.order.len(), 2);
    for line in [
        "session: away; holding screen changes and focus switches",
        "session: a screen change while away or settling; held",
        "session: focus reached a hidden window while away or settling; not switching",
        "session: back; settling before reading the screens",
        "session: settled; the monitors before and after",
        "before=m1, m2 after=m1, m2",
        "session: put back what was shown before",
        "focus=com.google.Chrome",
    ] {
        assert!(log.contains(line), "{line:?} not in:\n{log}");
    }
    for title in ["page", "chat", "api"] {
        assert!(!log.contains(&format!("\"{title}\"")), "a title in:\n{log}");
    }
}

#[test]
fn a_lone_laptop_screen_while_locked_does_not_turn_one_window_each_on() {
    // A monitor behind a dock goes dark at the lock and resyncs after
    // the wake; meanwhile macOS reports the laptop's screen alone. Taken
    // as an undocking, one window each turned on and spread the desk.
    use crate::platform::SessionEvent as S;
    let both = || vec![laptop("lap", 0.0), mon("ext", W)];
    let (f, h) = fake_with(
        both(),
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 400.0),
            win("com.c", "c", W),
        ],
    );
    let mut t = start(f, cfg_laptop(), None);
    assert!(!t.r.one_each_on);
    let ws1 = t.ws_of(h[0]);
    let n = t.r.workspaces.len();
    session(&mut t, S::Locked);
    t.replug(vec![laptop("lap", 0.0)]);
    assert!(!t.r.one_each_on, "not while locked");
    assert_eq!(t.r.order.len(), 2);
    session(&mut t, S::Unlocked);
    // Still the laptop alone a second after the unlock (Touch ID).
    t.elapse(Duration::from_secs(1));
    t.replug(vec![laptop("lap", 0.0)]);
    assert!(!t.r.one_each_on, "not while settling");
    // The external monitor back before the wait is out.
    t.fake().set_screens(both());
    t.pump();
    t.elapse(super::SCREENS_SETTLE);
    t.elapse(super::SESSION_SETTLE);
    t.settle();
    assert!(!t.r.session_held());
    assert!(!t.r.one_each_on);
    assert_eq!(t.r.order.len(), 2);
    assert_eq!(t.tiles_in(ws1), [h[0], h[1]], "nothing spread");
    assert_eq!(t.r.workspaces.len(), n, "no workspace made");
    // The displays sleeping and waking alone, no lock: the same.
    session(&mut t, S::ScreensSleep);
    t.replug(vec![laptop("lap", 0.0)]);
    session(&mut t, S::ScreensWake);
    t.replug(both());
    t.elapse(super::SESSION_SETTLE);
    t.settle();
    assert!(!t.r.one_each_on);
    assert_eq!(t.tiles_in(ws1), [h[0], h[1]]);
}

#[test]
fn a_monitor_that_really_went_while_locked_is_acted_on_after_the_settle() {
    use crate::platform::SessionEvent as S;
    let (f, h) = fake_with(
        vec![laptop("lap", 0.0), mon("ext", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", W)],
    );
    let mut t = start(f, cfg_laptop(), None);
    let log = log_of(|| {
        session(&mut t, S::Sleep);
        session(&mut t, S::Locked);
        // Undocked while asleep: the laptop alone, then and after.
        t.replug(vec![laptop("lap", 0.0)]);
        session(&mut t, S::Wake);
        assert!(t.r.session_held(), "still locked");
        session(&mut t, S::Unlocked);
        t.elapse(super::SESSION_SETTLE);
        t.settle();
    });
    assert!(!t.r.session_held());
    assert_eq!(t.r.order.len(), 1, "the monitor left");
    assert!(t.r.one_each_on, "the lone laptop, after the settle");
    let lap = t.mon_id("lap");
    assert_eq!(t.r.ws_monitor(t.ws_of(h[1])), lap, "its windows came along");
    assert!(log.contains("before=ext, lap after=lap"), "{log}");
    assert!(
        log.contains("session: the monitors changed while away; acting on it"),
        "{log}"
    );
}

#[test]
fn a_missed_unlock_or_a_key_ends_the_hold() {
    use crate::platform::SessionEvent as S;
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let mut t = start(f, cfg(), None);
    t.focus(h[1]);
    t.ok("move-node-to-workspace --create b");
    t.focus(h[0]);
    // Locked, and the system says so: held, however long.
    t.fake().set_screen_locked(Some(true));
    session(&mut t, S::Locked);
    for _ in 0..10 {
        t.elapse(super::APP_SCAN_EVERY);
    }
    assert!(t.r.session_held());
    // The unlock notification never came; the system says unlocked.
    t.fake().set_screen_locked(Some(false));
    t.elapse(super::APP_SCAN_EVERY);
    assert!(t.r.away == super::Away::default(), "taken as unlocked");
    t.elapse(super::SESSION_SETTLE);
    t.settle();
    assert!(!t.r.session_held());
    // A system that cannot say: a Tatami key ends it at once, and runs.
    t.fake().set_screen_locked(None);
    session(&mut t, S::Locked);
    for _ in 0..10 {
        t.elapse(super::APP_SCAN_EVERY);
    }
    assert!(t.r.session_held());
    t.focus(h[1]);
    assert_eq!(t.visible_name("m1"), "1");
    // A command still runs, and what it shows is what is kept.
    t.ok("workspace b");
    assert_eq!(t.visible_name("m1"), "b");
    t.key(RawKeyEvent::Flags { mods: alt() });
    assert_eq!(t.key(down(K_H, alt())), KeyDisposition::Swallow);
    t.drain();
    assert!(!t.r.session_held(), "the key ended it");
    assert_eq!(t.visible_name("m1"), "b", "not undone by the put back");
    t.ok("workspace 1");
    // An unlock with no lock seen settles all the same, then ends.
    session(&mut t, S::Unlocked);
    assert!(t.r.session_held());
    t.elapse(super::SESSION_SETTLE);
    t.settle();
    assert!(!t.r.session_held());
    assert_eq!(t.visible_name("m1"), "1");
    // A sleep whose wake was never reported: the clock runs, so it ended.
    session(&mut t, S::Sleep);
    for _ in 0..3 {
        t.elapse(super::APP_SCAN_EVERY);
    }
    assert!(t.r.session_held(), "not yet");
    for _ in 0..2 {
        t.elapse(super::APP_SCAN_EVERY);
    }
    assert!(!t.r.away.any(), "taken as awake");
    t.elapse(super::SESSION_SETTLE);
    t.settle();
    assert!(!t.r.session_held());
}

#[test]
fn an_adopting_daemon_keeps_no_placeholder_and_launches_nothing() {
    // The hot-swap manifest named a window that closed in the same
    // moment; the new daemon kept its slot beside plyterm for the
    // restore timeout: half a screen for a minute.
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let saved = saved_two(saved_win("com.a", "a"), saved_win("com.gone", "gone"));
    let now = Instant::now();
    let mut t = T {
        r: Reactor::new_with(f, cfg(), Some(saved), now, false),
        now,
        out: Vec::new(),
    };
    t.r.forget_pending();
    t.settle();
    assert!(t.r.restore.is_none(), "nothing waited for");
    assert_eq!(
        t.frame(h[0]),
        r(0.0, 0.0, W, H),
        "a has the whole monitor at once"
    );
    assert!(
        !t.calls().iter().any(|c| matches!(c, FakeCall::Launch(_))),
        "a quit app is not relaunched by a hot swap"
    );
}

#[test]
fn a_saved_row_comes_back_as_master_and_stack_under_the_master_default() {
    // Every desk and profile filed before the dwm default is a flat row
    // of tiles; restored as saved it stayed three vertical panes.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    let saved = saved_two(saved_win("com.a", "a"), saved_win("com.b", "b"));
    let mut c = cfg();
    c.layout.default = Layout::HMaster;
    let mut t = start(f, c, Some(saved));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 550.0, H), "a is the master");
    assert_eq!(t.frame(h[1]), r(550.0, 0.0, 450.0, H));
    // With a tiles default the saved orientation is kept.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    let mut saved = saved_two(saved_win("com.a", "a"), saved_win("com.b", "b"));
    if let SavedNode::Container { layout, .. } = &mut saved.monitors[0].workspaces[0].root {
        *layout = Layout::VTiles;
    }
    let mut t = start(f, cfg(), Some(saved));
    assert_eq!(
        t.frame(h[0]),
        r(0.0, 0.0, W, 400.0),
        "a column stays a column"
    );
}

#[test]
fn raising_a_window_whose_element_is_invalid_keeps_it() {
    // The platform refuses to activate an app for a window whose element
    // is invalid (TextEdit woken with no windows opened a new one), and
    // the reactor used to forget the window on that answer. A live
    // window's element is invalid around a lock too; only the destroy
    // event says gone.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    t.focus(h[0]);
    t.fake().set_behaviour(
        h[1],
        Behaviour {
            invalid: 1,
            ..Behaviour::default()
        },
    );
    let _ = t.run("focus right");
    assert!(
        t.r.by_handle.contains_key(&h[1]),
        "a failed raise is not a close"
    );
    assert_eq!(t.frame(h[0]).w, 500.0);
    t.event(PlatformEvent::WindowDestroyed(h[1]));
    assert!(!t.r.by_handle.contains_key(&h[1]));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
}

#[test]
fn only_a_key_brings_the_pointer_along() {
    // A test suite opening files in TextEdit on the big monitor dragged
    // the pointer there on every window; a focus macOS reports on its
    // own is not a reason to move the user's hand.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 100.0)],
    );
    let on_m1 = tatami_protocol::Point { x: 100.0, y: 100.0 };
    t.fake().set_mouse(on_m1);
    t.focus(h[1]);
    assert_eq!(
        crate::platform::Platform::mouse_location(t.fake()),
        Some(on_m1),
        "focus reported by macOS leaves the pointer alone"
    );
    t.focus(h[0]);
    t.ok("focus right");
    let p = crate::platform::Platform::mouse_location(t.fake()).unwrap();
    assert!(
        p.x >= W,
        "a focus key brings the pointer to the window's monitor"
    );
}

#[test]
fn a_profile_save_from_a_key_is_handed_to_the_daemon() {
    let (mut t, _h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let (res, out) = t.r.run_actions(
        &[tatami_protocol::Action::Profile(
            tatami_protocol::ProfileCmd::Save(Some("work".into())),
        )],
        t.now,
    );
    assert!(res.is_ok(), "{res:?}");
    assert!(out.iter().any(|o| matches!(
        o,
        Outcome::Profile(tatami_protocol::ProfileCmd::Save(Some(n))) if n == "work"
    )));
}

#[test]
fn a_floating_window_parked_by_a_dead_daemon_is_pulled_back() {
    // Parked one point inside the bottom-right corner, where a killed
    // daemon left it; a built-in rule floats it on adoption.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.apple.calculator", "Calculator", 0.0),
        ],
    );
    f.user_set_frame(h[1], Rect::new(W - 1.0, H - 1.0, 300.0, 200.0));
    f.take_events();
    let mut t = start(f, cfg(), None);
    t.settle();
    let r = t.frame(h[1]);
    assert_eq!(t.r.wins[t.r.by_handle[&h[1]]].w.kind, WindowKind::Floating);
    assert!(
        r.x >= 0.0 && r.right() <= W && r.y >= 0.0 && r.bottom() <= H,
        "back on the monitor: {r:?}"
    );
}

#[test]
fn resize_keeps_growing_until_the_neighbour_hits_its_minimum() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    t.focus(h[0]);
    let mut last = t.frame(h[0]).w;
    let args: Vec<String> = ["resize", "width", "+100"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for _ in 0..8 {
        // Past the sliver the command reports "cannot resize further"; the
        // width must never go down on the way there.
        let _ = t.r.handle_request(&args, t.now);
        t.settle();
        let w = t.frame(h[0]).w;
        assert!(w >= last, "shrank: {w} < {last}");
        last = w;
    }
    assert!(
        last >= W * 0.9,
        "a should reach nearly the whole row, got {last}"
    );
}

#[test]
fn resize_in_an_overflowing_row_still_grows_the_focused_tile() {
    // Four minimum widths that exceed the monitor: the row is in overlap
    // mode. Growing one tile must still make it wider (it overlaps more).
    let m = MonitorInfo {
        uuid: "wide".into(),
        name: "wide".into(),
        frame: Rect::new(0.0, 0.0, 1920.0, 1080.0),
        visible: Rect::new(0.0, 0.0, 1920.0, 1080.0),
        is_main: true,
        builtin: false,
    };
    let (f, h) = fake_with(
        vec![m],
        &[
            win("com.bruno", "Bruno", 0.0),
            win("com.chrome", "Chrome", 480.0),
            win("com.claude", "Claude", 960.0),
            win("com.finder", "Finder", 1440.0),
        ],
    );
    for (i, w) in [700.0, 500.0, 600.0, 485.0].into_iter().enumerate() {
        f.set_behaviour(
            h[i],
            Behaviour {
                min_size: Some(Size { w, h: 0.0 }),
                ..Behaviour::default()
            },
        );
    }
    let mut t = start_logged(f, cfg(), None);
    t.calls();
    t.focus(h[1]);
    let before = t.frame(h[1]).w;
    for _ in 0..4 {
        t.ok("resize width +100");
    }
    let after = t.frame(h[1]).w;
    eprintln!("chrome: {before} -> {after}");
    assert!(after >= before + 300.0, "grew: {before} -> {after}");
    for &w in &h {
        let r = t.frame(w);
        assert!(r.x >= 0.0 && r.right() <= 1920.0, "on screen: {r:?}");
    }
}

#[test]
fn focusing_another_monitor_by_key_brings_the_pointer_along() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.ok("focus-monitor next");
    let p = t.fake().mouse_location().expect("pointer");
    assert!(p.x >= W, "pointer moved to the second monitor: {p:?}");
    // The next chord therefore acts on the second monitor.
    t.ok("workspace-new web");
    let m2 =
        t.r.monitors
            .iter()
            .find(|(_, m)| m.info.uuid == "m2")
            .map(|(i, _)| i)
            .unwrap();
    let vis = t.r.model.visible_on(m2).unwrap();
    assert_eq!(t.r.model.name_of(vis), Some("web"));
    // And focus crossing an edge does the same on the way back.
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.ok("workspace 2");
    t.ok("focus left");
    let p = t.fake().mouse_location().unwrap();
    assert!(
        p.x < W,
        "pointer followed focus back to the first monitor: {p:?}"
    );
}

#[test]
fn overview_is_an_outline_with_the_current_monitor_expanded() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.focus(h[1]); // focus on m2: the overview opens with m2 expanded
    t.calls();
    t.ok("overview");
    assert!(t.r.overview);
    let (m1, m2) = (t.mon_id("m1"), t.mon_id("m2"));
    let (b, a) = (t.r.by_handle[&h[1]], t.r.by_handle[&h[0]]);
    let (rows, items) = t.r.overview_rows();
    let text: String = rows
        .iter()
        .map(|r| format!("{}|{}\n", r.key, r.desc))
        .collect();
    assert!(
        text.contains("▸|  1  Display m1  (1)\n")
            && text.contains("|    1 *  a\n")
            && text.contains("▾|  2  Display m2 ◆\n")
            && text.contains("|    2 *\n"),
        "{text}"
    );
    let (w1, w2) = (t.ws_of(h[0]), t.ws_of(h[1]));
    assert_eq!(
        items,
        vec![
            OverviewItem::Monitor(m1),
            OverviewItem::Workspace(w1),
            OverviewItem::Monitor(m2),
            OverviewItem::Workspace(w2),
            OverviewItem::Window(b)
        ],
        "m1 collapsed to its workspaces, m2 expanded: {text}"
    );
    assert_eq!(
        t.r.overview_sel, 4,
        "highlight starts on the focused window"
    );
    assert_eq!(
        rows[0].command,
        vec!["overview".to_string(), "1".into()],
        "a header's click expands it"
    );
    // The sheet went to the main monitor (m1), not the pointer's (m2).
    let shown_on = t
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::OverlayOn(uuid) => Some(uuid),
            _ => None,
        })
        .next_back();
    assert_eq!(shown_on.as_deref(), Some("m1"));
    // `1` expands the first monitor and highlights its header; a click on
    // a header does the same and keeps what is already open.
    let down = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    assert_eq!(t.key(down(18)), KeyDisposition::Swallow);
    assert_eq!(
        t.r.overview_rows().1,
        vec![
            OverviewItem::Monitor(m1),
            OverviewItem::Workspace(w1),
            OverviewItem::Window(a),
            OverviewItem::Monitor(m2),
            OverviewItem::Workspace(w2),
            OverviewItem::Window(b)
        ]
    );
    assert_eq!(t.r.overview_sel, 0);
    t.event(PlatformEvent::Command(vec!["overview".into(), "2".into()]));
    assert_eq!(t.r.overview_rows().1.len(), 6, "m1 stays open");
    assert_eq!(t.r.overview_sel, 3, "the clicked header is highlighted");
    // A second `overview` closes.
    t.ok("overview");
    assert!(!t.r.overview);
}

#[test]
fn overview_arrows_walk_the_outline_and_expand_or_collapse_monitors() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.ok("overview");
    let (m1, m2) = (t.mon_id("m1"), t.mon_id("m2"));
    let (a, b) = (t.r.by_handle[&h[0]], t.r.by_handle[&h[1]]);
    let down = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    let (w1, w2) = (t.ws_of(h[0]), t.ws_of(h[1]));
    assert_eq!(
        t.r.overview_items[t.r.overview_sel],
        OverviewItem::Window(a)
    );
    // → on a window changes nothing.
    assert_eq!(t.key(down(124)), KeyDisposition::Swallow);
    assert_eq!(t.r.overview_items.len(), 5);
    // ← from a window hides its monitor's windows and lands on the header;
    // the workspaces stay listed.
    assert_eq!(t.key(down(123)), KeyDisposition::Swallow);
    assert_eq!(
        t.r.overview_items,
        vec![
            OverviewItem::Monitor(m1),
            OverviewItem::Workspace(w1),
            OverviewItem::Monitor(m2),
            OverviewItem::Workspace(w2)
        ]
    );
    assert_eq!(t.r.overview_sel, 0);
    // ↓↓ to m2, → expands it in place, ↓↓ onto b, Enter focuses b.
    t.key(down(125));
    assert_eq!(t.key(down(125)), KeyDisposition::Swallow);
    assert_eq!(t.key(down(124)), KeyDisposition::Swallow);
    assert_eq!(
        t.r.overview_items,
        vec![
            OverviewItem::Monitor(m1),
            OverviewItem::Workspace(w1),
            OverviewItem::Monitor(m2),
            OverviewItem::Workspace(w2),
            OverviewItem::Window(b)
        ]
    );
    assert_eq!(t.r.overview_sel, 2, "the highlight stays on the header");
    let (rows, _) = t.r.overview_rows();
    assert!(
        rows.iter()
            .any(|r| r.key == "▾" && r.desc.starts_with("▶ 2  ")),
        "{rows:?}"
    );
    // Enter on a header toggles it too.
    assert_eq!(t.key(down(36)), KeyDisposition::Swallow);
    assert_eq!(t.r.overview_items.len(), 4);
    assert_eq!(t.key(down(36)), KeyDisposition::Swallow);
    assert_eq!(t.r.overview_items.len(), 5);
    t.key(down(125));
    assert_eq!(t.key(down(125)), KeyDisposition::Swallow);
    assert_eq!(t.key(down(36)), KeyDisposition::Swallow);
    t.drain();
    assert!(!t.r.overview);
    assert_eq!(t.r.focused, Some(b));
    // A search looks under collapsed monitors too.
    t.ok("overview");
    t.key(down(123)); // collapse m2 (focused now)
    assert_eq!(t.r.overview_items.len(), 4);
    assert_eq!(t.key(down(44)), KeyDisposition::Swallow); // `/`
    assert_eq!(t.key(down(46)), KeyDisposition::Swallow); // `m`
    assert_eq!(t.key(down(18)), KeyDisposition::Swallow); // `1`: "Display m1"
    assert_eq!(t.r.overview_items, vec![OverviewItem::Window(a)]);
    let (rows, _) = t.r.overview_rows();
    assert!(
        !rows.iter().any(|r| r.desc.contains("Display m2")),
        "a monitor with no match has no header: {rows:?}"
    );
}

#[test]
fn the_overview_outlines_the_highlighted_monitor_on_screen() {
    // The list says which monitor the highlight is on; the desk shows it
    // too, with an outline that follows the highlight and goes when the
    // overview closes.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.calls();
    t.ok("overview");
    assert!(
        t.calls().contains(&FakeCall::Mark(Some(r(0.0, 0.0, W, H)))),
        "the highlight starts on a, outlined where it stands"
    );
    let down = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    t.key(down(123)); // ← collapses m1 onto its header
    t.key(down(125)); // ↓ to m1's workspace
    t.key(down(125)); // ↓ to m2's header
    t.drain();
    assert!(
        t.calls().contains(&FakeCall::Mark(Some(r(W, 0.0, W, H)))),
        "a header outlines its monitor"
    );
    t.key(down(126)); // ↑ to m1's workspace: its monitor
    t.drain();
    assert!(
        t.calls().contains(&FakeCall::Mark(Some(r(0.0, 0.0, W, H)))),
        "a workspace outlines its monitor"
    );
    t.key(down(53)); // Esc
    t.drain();
    assert_eq!(
        t.calls().iter().rfind(|c| matches!(c, FakeCall::Mark(_))),
        Some(&FakeCall::Mark(None)),
        "closing takes the outline down"
    );
}

#[test]
fn a_letter_on_the_overview_focuses_that_window_anywhere() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.ok("overview");
    let down = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    // m2 is collapsed; `2` (keycode 19) expands it, and b is letter `b` (11).
    assert_eq!(t.key(down(11)), KeyDisposition::Pass, "no such letter yet");
    t.drain();
    t.ok("overview");
    assert_eq!(t.key(down(19)), KeyDisposition::Swallow);
    assert_eq!(t.key(down(11)), KeyDisposition::Swallow);
    t.drain();
    assert!(!t.r.overview, "closed after the pick");
    assert_eq!(t.r.focused, Some(t.r.by_handle[&h[1]]));
    let p = t.fake().mouse_location().unwrap();
    assert!(p.x >= W, "pointer followed to the second monitor: {p:?}");
    // Esc closes without picking.
    t.ok("overview");
    assert_eq!(t.key(down(53)), KeyDisposition::Swallow);
    t.drain();
    assert!(!t.r.overview);
}

#[test]
fn overview_search_filters_the_windows_and_enter_focuses_the_highlighted_match() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "alpha notes", 0.0),
            win("com.b", "beta", 300.0),
            win("com.c", "gamma", 600.0),
        ],
    );
    t.focus(h[0]);
    t.ok("overview");
    let down = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    // `/` (44) starts the search; `g` (5) narrows to gamma.
    assert_eq!(t.key(down(44)), KeyDisposition::Swallow);
    assert_eq!(t.key(down(5)), KeyDisposition::Swallow);
    t.drain();
    let (rows, items) = t.r.overview_rows();
    assert_eq!(
        items,
        vec![OverviewItem::Window(t.r.by_handle[&h[2]])],
        "only gamma matches"
    );
    assert!(
        rows.iter()
            .any(|r| r.key.is_empty() && r.desc.starts_with("    ▶ ") && r.desc.contains("gamma")),
        "{rows:?}"
    );
    assert!(!rows.iter().any(|r| r.desc.contains("alpha")), "{rows:?}");
    // Backspace to an empty query keeps search mode; one more leaves it.
    assert_eq!(t.key(down(51)), KeyDisposition::Swallow);
    assert_eq!(t.r.overview_query.as_deref(), Some(""));
    assert_eq!(t.r.overview_rows().1.len(), 3);
    // ↓ (125) moves the highlight to beta; Enter (36) focuses it.
    assert_eq!(t.key(down(125)), KeyDisposition::Swallow);
    assert_eq!(t.key(down(36)), KeyDisposition::Swallow);
    t.drain();
    assert!(!t.r.overview);
    assert_eq!(t.r.focused, Some(t.r.by_handle[&h[1]]));
}

#[test]
fn overview_search_lists_matching_keys_and_enter_runs_the_binding() {
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "alpha", 0.0)]);
    t.focus(h[0]);
    t.ok("overview");
    let down = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    let chord = |s: &str| tatami_keymap::KeyChord::parse(s).unwrap();
    // `/` (44) then `hot` (4, 31, 17): no window matches; the service
    // mode's `u` does, shown as the keys you would press.
    for k in [44, 4, 31, 17] {
        assert_eq!(t.key(down(k)), KeyDisposition::Swallow);
    }
    let (rows, items) = t.r.overview_rows();
    let service = t.r.keymap.modes().iter().position(|m| m == "service");
    assert!(service.is_some());
    assert_eq!(
        items,
        vec![OverviewItem::Key {
            mode: service,
            chord: chord("u"),
        }]
    );
    let row = rows
        .iter()
        .find(|r| r.desc.contains("hot-swap"))
        .expect("a key row");
    assert!(row.desc.starts_with("  ▶ alt+s u"), "{row:?}");
    assert_eq!(row.command, ["trigger-binding", "u", "--mode", "service"]);
    assert!(
        rows.iter().any(|r| r.desc.contains("keys  (1)")),
        "{rows:?}"
    );
    // Enter (36) runs it as the chord would, once the sheet is gone.
    assert_eq!(t.key(down(36)), KeyDisposition::Swallow);
    t.drain();
    assert!(!t.r.overview);
    assert!(t.out.contains(&Outcome::HotSwap), "{:?}", t.out);

    // A mode's name finds the chord that opens it and the keys inside it;
    // Enter on the opener enters the mode.
    t.ok("overview");
    for k in [44, 15, 14, 1, 34, 6, 14] {
        t.key(down(k)); // `/resize`
    }
    let (_, items) = t.r.overview_rows();
    let opener = OverviewItem::Key {
        mode: None,
        chord: chord("alt+r"),
    };
    let at = items
        .iter()
        .position(|&i| i == opener)
        .expect("alt+r listed");
    let resize = t.r.keymap.modes().iter().position(|m| m == "resize");
    assert!(
        items.contains(&OverviewItem::Key {
            mode: resize,
            chord: chord("h"),
        }),
        "{items:?}"
    );
    for _ in 0..at {
        t.key(down(125)); // ↓
    }
    assert_eq!(t.key(down(36)), KeyDisposition::Swallow);
    t.drain();
    assert!(!t.r.overview);
    assert_eq!(t.r.keys.mode(), Some("resize"));
}

#[test]
fn a_parked_sibling_window_surfacing_after_our_raise_does_not_switch_workspaces() {
    // Chrome has a window on each monitor; the one on m2 is parked on a
    // hidden workspace. Focusing the m1 window (the overview, `focus
    // --window-id`) activates Chrome, and macOS reports the parked window
    // as focused first. That must not switch m2's workspace.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", 1000.0)],
        &[
            win("com.chrome", "a", 0.0),
            win("com.chrome", "b", 1000.0),
            win("com.other", "c", 300.0),
            // m2's 2 keeps a window: emptied, it would give way to 5.
            win("com.other", "d", 1300.0),
        ],
    );
    t.focus(h[1]);
    t.ok("move-node-to-workspace 5");
    let b = t.r.by_handle[&h[1]];
    let ws_b = t.r.wins[b].ws;
    assert!(!t.r.model.is_visible(ws_b), "b is parked on m2's 5");
    let m2 = t.mon_id("m2");
    let shown = t.r.model.visible_on(m2);
    t.focus(h[2]);
    t.ok(&format!("focus --window-id {}", h[0].0));
    assert_eq!(t.focused(), Some(h[0]));
    // The echo: Chrome's old key window, parked, reported focused.
    t.focus(h[1]);
    assert_eq!(t.r.model.visible_on(m2), shown, "m2 keeps its workspace");
    assert!(!t.r.model.is_visible(ws_b));
    assert_eq!(
        t.focused(),
        Some(h[0]),
        "the asked-for window stays focused"
    );
    assert!(
        t.calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Raise(x) if *x == h[0])),
        "the asked-for window is raised again"
    );
    // A second later the same event is the user (Cmd-tab, the Dock).
    t.now += Duration::from_secs(2);
    t.focus(h[1]);
    assert!(t.r.model.is_visible(ws_b), "a real focus switches it in");
}

#[test]
fn overview_window_rows_carry_a_focus_command_for_clicks() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 500.0)],
    );
    t.ok("overview");
    let (rows, _) = t.r.overview_rows();
    let cmd = &rows.iter().find(|r| r.desc.contains('b')).unwrap().command;
    assert_eq!(
        cmd,
        &[
            "focus".to_string(),
            "--window-id".into(),
            h[1].0.to_string()
        ]
    );
    t.event(PlatformEvent::Command(cmd.clone()));
    assert_eq!(t.r.focused, Some(t.r.by_handle[&h[1]]));
}

#[test]
fn a_menu_workspace_row_switches_the_monitor_it_is_listed_under() {
    // Each monitor has its own workspaces and the row sits under its
    // monitor's header; picking it must switch that monitor, whichever
    // one has focus (the menu bar is usually on another one).
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W)],
    );
    t.focus(h[1]);
    t.ok("workspace 5");
    assert_eq!(t.visible_name("m2"), "5");
    t.focus(h[0]);
    assert_eq!(t.r.focused_monitor, t.mon_id("m1"));
    let rows = t.r.menu_items();
    let m2 = rows
        .iter()
        .position(|r| r.title.starts_with("Display m2"))
        .unwrap();
    let row = rows[m2 + 1..]
        .iter()
        .find(|r| r.title.starts_with("2 "))
        .unwrap();
    t.event(PlatformEvent::Command(row.command.clone()));
    assert_eq!(t.visible_name("m2"), "2", "m2 switched");
    assert_eq!(t.visible_name("m1"), "1", "m1 untouched");
    assert_eq!(t.r.focused_monitor, t.mon_id("m2"));
    // The menu makes and names workspaces too, on the sheet.
    assert!(rows.iter().any(|r| r.command == ["workspace-new"]));
    assert!(rows.iter().any(|r| r.command == ["rename-workspace"]));
}

#[test]
fn overview_monitor_setting_overrides_the_main_display() {
    let (f, _h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    let mut c = cfg();
    c.general.overview_monitor = "m2".into(); // part of "Display m2"
    let mut t = start(f, c, None);
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.ok("overview");
    let shown_on = t
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::OverlayOn(uuid) => Some(uuid),
            _ => None,
        })
        .next_back();
    assert_eq!(shown_on.as_deref(), Some("m2"));
    t.ok("overview");
    // A number works too, and `pointer` follows the mouse.
    t.r.reload_config(
        {
            let mut c = cfg();
            c.general.overview_monitor = "1".into();
            c
        },
        t.now,
    );
    t.ok("overview");
    let last = t
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::OverlayOn(u) => Some(u),
            _ => None,
        })
        .next_back();
    assert_eq!(last.as_deref(), Some("m1"));
}

#[test]
fn by_default_each_new_window_gets_its_own_workspace_and_is_shown() {
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg_own(), None);
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "alone on its workspace");
    assert_eq!(
        ws_name_of(&t, h[0]),
        "a",
        "the monitor's first workspace, empty, took the app's name"
    );
    let pid = t.fake().add_app("com.code", "Code");
    let b = t
        .fake()
        .add_window(pid, "lib.rs", r(10.0, 10.0, 300.0, 300.0));
    t.settle();
    let m1 = t.mon_id("m1");
    let vis = t.r.model.visible_on(m1).unwrap();
    assert_eq!(
        t.r.model.name_of(vis),
        Some("code"),
        "the new window opened a workspace named after its app and we are on it"
    );
    assert_eq!(t.r.wins[t.r.by_handle[&b]].ws, vis);
    assert_eq!(t.frame(b), r(0.0, 0.0, W, H), "it fills the screen");
    // A further window of the app: one of its own, `code-2`; moving it
    // onto `code` tiles the two there.
    let c = t
        .fake()
        .add_window(pid, "main.rs", r(10.0, 10.0, 300.0, 300.0));
    t.settle();
    assert_eq!(
        t.r.model.name_of(t.r.model.visible_on(m1).unwrap()),
        Some("code-2")
    );
    t.ok("move-node-to-workspace code --focus-follows-window");
    assert_eq!(
        t.r.model.name_of(t.r.model.visible_on(m1).unwrap()),
        Some("code")
    );
    assert_eq!(t.frame(b).w + t.frame(c).w, W, "b and c share code");
    // code-2 is empty and hidden: gone, so the next window reuses the name.
    assert!(t.r.model.find("code-2").is_none());
    let d = t.fake().add_window(pid, "x.rs", r(0.0, 0.0, 100.0, 100.0));
    t.settle();
    assert_eq!(
        t.r.model.name_of(t.r.wins[t.r.by_handle[&d]].ws),
        Some("code-2")
    );
}

#[test]
fn own_workspaces_are_not_limited_by_the_names_list() {
    // `[workspaces] names` names what a spread makes; a program's own
    // workspace is named after the program, so the list running out no
    // longer sends a window into the visible workspace.
    let (f, _h) = fake_with(vec![mon("m1", 0.0)], &[]);
    let mut c = cfg_own();
    c.workspaces.names = vec!["1".into(), "2".into()];
    let mut t = start(f, c, None);
    let pid = t.fake().add_app("com.code", "Code");
    let a = t.fake().add_window(pid, "a", r(0.0, 0.0, 100.0, 100.0));
    t.settle();
    let b = t.fake().add_window(pid, "b", r(0.0, 0.0, 100.0, 100.0));
    t.settle();
    let cw = t.fake().add_window(pid, "c", r(0.0, 0.0, 100.0, 100.0));
    t.settle();
    assert_eq!(ws_name_of(&t, a), "code");
    assert_eq!(ws_name_of(&t, b), "code-2");
    assert_eq!(ws_name_of(&t, cw), "code-3");
    assert_eq!(t.frame(cw), r(0.0, 0.0, W, H));
}

#[test]
fn overview_arrows_and_enter_work_without_a_search() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 300.0),
            win("com.c", "c", 600.0),
        ],
    );
    t.focus(h[1]);
    t.ok("overview");
    assert_eq!(
        t.r.overview_sel, 3,
        "highlight starts on the focused window (under the header and 1)"
    );
    let (rows, _) = t.r.overview_rows();
    assert!(
        rows.iter()
            .any(|r| r.key == "b" && r.desc.starts_with("    ▶ ")),
        "{rows:?}"
    );
    let down = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    assert_eq!(t.key(down(125)), KeyDisposition::Swallow); // ↓ → c
    assert_eq!(t.key(down(36)), KeyDisposition::Swallow); // Enter
    t.drain();
    assert!(!t.r.overview);
    assert_eq!(t.r.focused, Some(t.r.by_handle[&h[2]]));
}

#[test]
fn two_displays_sharing_a_uuid_are_two_monitors() {
    // macOS gives identical panels without a serial the same display
    // uuid. Taken at face value the pair is one monitor to the reactor:
    // one window per pair stays, and `alt+1` after `alt+2` lays the
    // left monitor's windows out on the right one.
    let twin = |x: f64| MonitorInfo {
        uuid: "same".into(),
        name: format!("Twin {x}"),
        frame: Rect::new(x, 0.0, W, H),
        visible: Rect::new(x, 0.0, W, H),
        is_main: x == 0.0,
        builtin: false,
    };
    let (f, h) = fake_with(
        vec![twin(0.0), twin(W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W)],
    );
    let mut t = start(f, cfg(), None);
    assert_eq!(t.r.order.len(), 2, "both twins are monitors");
    let uuids: Vec<String> = t.r.order.iter().map(|&m| t.r.mon_uuid(m)).collect();
    assert_eq!(uuids, ["same", "same#2"], "left to right, suffixed");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a fills the left twin");
    assert_eq!(t.frame(h[1]), r(W, 0.0, W, H), "b fills the right twin");
    // The same pair again is the same desk: nothing folds or moves.
    let desk = t.r.desk_id();
    t.replug(vec![twin(0.0), twin(W)]);
    assert_eq!(t.r.desk_id(), desk, "the desk id is stable");
    assert_eq!(t.r.order.len(), 2);
    assert_eq!(t.frame(h[1]), r(W, 0.0, W, H), "b stays on the right twin");
}

#[test]
fn a_float_carried_to_another_monitor_changes_workspace() {
    // plyterm, floated on the left monitor and then put on the centre
    // one, stayed in the left workspace 1: `alt+2` there hid it along
    // with the tiles, and `alt+1` showed it fitted into the left monitor.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 300.0)],
    );
    let m2 = t.mon_id("m2");
    t.focus(h[1]);
    t.ok("layout floating");
    let there = Rect::new(W + 100.0, 50.0, 400.0, 300.0);
    t.fake().user_set_frame(h[1], there);
    t.settle();
    let b = t.r.wins[t.r.by_handle[&h[1]]].ws;
    assert_eq!(t.r.ws_monitor(b), m2, "b now belongs to the second monitor");
    assert_eq!(t.frame(h[1]), there, "and was not moved");
    // Switching the first monitor away and back leaves it alone.
    t.ok("workspace 2");
    assert_eq!(t.frame(h[1]), there, "b is not hidden with monitor 1");
    t.ok("workspace 1");
    assert_eq!(t.frame(h[1]), there, "nor fitted back into it");
    assert_eq!(
        t.frame(h[0]),
        r(0.0, 0.0, W, H),
        "a has monitor 1 to itself"
    );
}

#[test]
fn resting_on_a_hidden_window_in_the_overview_peeks_at_its_workspace() {
    // The list names a window on a hidden workspace; the room shows it
    // after the highlight rests there a moment, outlined, and shows what
    // it did before once the overview closes without picking it. (The
    // apps' names are not the titles' letters: their workspaces are
    // named after them, and a search finds a workspace by name first.)
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.x", "bravo", W),
            win("com.y", "charlie", W + 10.0),
        ],
    );
    let mut t = start(f, cfg_own(), None);
    let m2 = t.mon_id("m2");
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    let ws = |t: &T, i: usize| t.r.wins[t.r.by_handle[&h[i]]].ws;
    let before = t.r.model.visible_on(m2).unwrap();
    let (hidden, letter) = if before == ws(&t, 1) {
        (2, 8) // charlie: `c`
    } else {
        (1, 11) // bravo: `b`
    };
    assert!(!t.r.model.is_visible(ws(&t, hidden)));
    t.ok("overview");
    let down = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    t.key(down(44)); // `/` search
    t.key(down(letter));
    t.drain();
    assert_eq!(
        t.r.overview_items.first(),
        Some(&OverviewItem::Window(t.r.by_handle[&h[hidden]])),
        "the search found the hidden window"
    );
    assert!(
        !t.r.model.is_visible(ws(&t, hidden)),
        "nothing changes until the highlight rests"
    );
    t.calls();
    t.settle();
    assert!(
        t.r.model.is_visible(ws(&t, hidden)),
        "its workspace is shown on its monitor"
    );
    let calls = t.calls();
    assert_eq!(
        calls.iter().rfind(|c| matches!(c, FakeCall::Mark(_))),
        Some(&FakeCall::Mark(Some(r(W, 0.0, W, H)))),
        "and the window is outlined where it now shows"
    );
    assert!(
        calls.contains(&FakeCall::Raise(h[hidden])),
        "and brought to the front"
    );
    assert_eq!(
        t.r.focused,
        Some(t.r.by_handle[&h[0]]),
        "nothing was focused"
    );
    t.calls();
    t.key(down(53)); // Esc
    t.drain();
    t.settle();
    assert!(!t.r.overview);
    assert_eq!(
        t.r.model.visible_on(m2),
        Some(before),
        "closing puts the monitor back on what it showed"
    );
    assert_eq!(t.r.focused_monitor, t.mon_id("m1"));
    assert!(
        t.calls().contains(&FakeCall::Raise(h[0])),
        "and the window that was in front comes back in front"
    );
}

#[test]
fn shift_on_the_overview_sends_the_highlighted_window_or_closes_it() {
    // Shift acts on the highlighted window as the chords do on the
    // focused one: ⇧→ sends it to the next monitor's visible workspace,
    // ⇧Enter to a workspace picked by name (a new name makes one on its
    // monitor); `q` closes it. The overview stays open through all of it.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 300.0),
            win("com.c", "c", W + 10.0),
        ],
    );
    let m2 = t.mon_id("m2");
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.ok("overview");
    let shifted = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
        repeat: false,
    };
    let a = t.r.by_handle[&h[0]];
    let c = t.r.by_handle[&h[2]];
    assert_eq!(t.key(shifted(124)), KeyDisposition::Swallow); // ⇧→
    t.settle();
    assert_eq!(
        t.r.wins[a].ws, t.r.wins[c].ws,
        "a joined c on the second monitor"
    );
    assert!(t.r.overview, "the overview stays open");
    assert_eq!(
        t.r.overview_items.get(t.r.overview_sel),
        Some(&OverviewItem::Window(a)),
        "the highlight follows the window"
    );
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H), "b has the first monitor");
    assert_eq!(
        t.r.focused,
        Some(t.r.by_handle[&h[1]]),
        "focus stays on the workspace a left, as after the chord"
    );
    let plain = |code: u16| RawKeyEvent::Down {
        keycode: code,
        mods: Mods::default(),
        repeat: false,
    };
    assert_eq!(t.key(shifted(36)), KeyDisposition::Swallow); // ⇧Enter
    for k in [46, 0, 34, 37] {
        t.key(plain(k)); // m a i l
    }
    assert_eq!(t.key(plain(36)), KeyDisposition::Swallow); // Enter
    t.settle();
    assert_eq!(t.r.ws_name(t.r.wins[a].ws), "mail", "a is on mail");
    assert_eq!(t.r.ws_monitor(t.r.wins[a].ws), m2, "of the second monitor");
    assert_ne!(t.r.wins[a].ws, t.r.wins[c].ws);
    assert_eq!(
        t.r.overview_items.get(t.r.overview_sel),
        Some(&OverviewItem::Window(a)),
        "the highlight follows the window"
    );
    t.calls();
    assert_eq!(t.key(plain(12)), KeyDisposition::Swallow); // q
    t.settle();
    assert!(t.calls().contains(&FakeCall::Close(h[0])));
    assert!(!t.r.by_handle.contains_key(&h[0]), "a is gone");
    assert!(t.r.overview, "the overview is still open");
    t.key(RawKeyEvent::Down {
        keycode: 53,
        mods: Mods::default(),
        repeat: false,
    });
    t.drain();
    assert!(!t.r.overview);
}

#[test]
fn the_overview_is_a_list_and_shows_its_keys_only_on_request() {
    // The title is one word, a collapsed monitor carries its window
    // count and lists its workspaces by name, an open one lists the
    // windows under each workspace, and `?` adds the keys.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.ok("overview");
    let c = t.r.overview_content();
    assert_eq!(c.title, "desk");
    assert_eq!(
        c.exit_hint,
        "↑↓ move  Enter go  / search  ? keys  Esc close"
    );
    let descs =
        |c: &crate::OverlayContent| c.rows.iter().map(|r| r.desc.clone()).collect::<Vec<_>>();
    let d = descs(&c);
    assert!(d.iter().any(|x| x.contains("2  Display m2  (1)")), "{d:?}");
    assert!(
        d.iter()
            .any(|x| x.contains("1  Display m1") && !x.contains('(')),
        "{d:?}"
    );
    assert!(
        d.iter().any(|x| x == "    1 *"),
        "m1's one workspace: {d:?}"
    );
    assert!(
        d.iter().any(|x| x == "    2 *  b"),
        "m2's, with its program: {d:?}"
    );
    assert!(
        !d.iter().any(|x| x.contains("close the highlighted window")),
        "{d:?}"
    );
    let shifted = RawKeyEvent::Down {
        keycode: 44,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
        repeat: false,
    };
    assert_eq!(t.key(shifted), KeyDisposition::Swallow); // ?
    let c = t.r.overview_content();
    assert!(
        descs(&c)
            .iter()
            .any(|x| x.contains("close the highlighted window"))
    );
    assert_eq!(
        c.exit_hint,
        "↑↓ move  Enter go  / search  ? hide keys  Esc close"
    );
    assert_eq!(t.key(shifted), KeyDisposition::Swallow);
    assert!(
        !descs(&t.r.overview_content())
            .iter()
            .any(|x| x.contains("close the highlighted window"))
    );
    // A second workspace on a monitor is a line of its own, by name.
    t.ok("overview");
    assert!(!t.r.overview);
    t.ok("workspace-new web");
    t.ok("workspace 1");
    // `persistent`: emptied, "1" stays shown (else web would show in its
    // place and "1" would go: `leave_emptied`).
    t.r.cfg.workspaces.persistent = vec!["1".into()];
    t.ok("move-node-to-workspace web");
    t.ok("overview");
    let d = descs(&t.r.overview_content());
    assert!(
        d.iter().any(|x| x == "  ▶ 1 *  (empty)"),
        "the empty shown one, highlighted (no window is focused): {d:?}"
    );
    assert!(d.iter().any(|x| x == "    web"), "{d:?}");
    assert!(d.iter().any(|x| x == "      a"), "a under web: {d:?}");
    let at = |s: &str| d.iter().position(|x| x.contains(s)).unwrap();
    assert!(
        at("web") < at("1 *  (empty)"),
        "the empty one is listed after the one with a window: {d:?}"
    );
    let empty =
        t.r.overview_content()
            .rows
            .into_iter()
            .find(|r| r.desc.contains("(empty)"))
            .unwrap();
    assert!(empty.dim, "and drawn dim");
}

#[test]
fn the_platform_is_told_which_keys_to_grab() {
    // Normal mode: the bound leader chords and nothing else. A mode, the
    // overview or a pinned sheet takes the whole keyboard, and gives it
    // back when it ends.
    use crate::KeyScope;
    use tatami_keymap::KeyChord;
    let (mut t, _h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let chords = |t: &mut T| match t.fake().key_scope() {
        Some(KeyScope::Chords(c)) => c,
        other => panic!("expected chords, got {other:?}"),
    };
    let c = chords(&mut t);
    assert!(c.contains(&KeyChord::parse("alt+h").unwrap()));
    assert!(c.contains(&KeyChord::parse("alt+shift+n").unwrap()));
    assert!(
        !c.contains(&KeyChord::parse("alt+1").unwrap()),
        "numbered workspaces are gone, and their keys reach the apps"
    );
    assert!(c.iter().all(|c| c.mods.alt), "only leader chords: {c:?}");
    t.ok("mode resize");
    assert_eq!(t.fake().key_scope(), Some(KeyScope::All));
    t.ok("normal");
    assert_eq!(chords(&mut t), c);
    t.ok("overview");
    assert_eq!(t.fake().key_scope(), Some(KeyScope::All));
    t.key(RawKeyEvent::Down {
        keycode: 53,
        mods: Mods::default(),
        repeat: false,
    });
    t.drain();
    assert_eq!(chords(&mut t), c);
    t.ok("help");
    assert_eq!(t.fake().key_scope(), Some(KeyScope::All), "a pinned sheet");
}

#[test]
fn info_shows_a_commands_output_until_a_key_closes_it() {
    // `info` asks the daemon to run the configured command and shows the
    // sheet at once; the output arrives later, row by row; any key
    // closes the sheet and is swallowed. Without a command it is an
    // error, not an empty sheet.
    let (mut t, _h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let err = t.r.handle_request(&["info".to_string()], Instant::now()).0;
    assert!(!err.ok && err.error.contains("[info]"), "{err:?}");
    assert!(t.r.info.is_none());

    t.r.cfg.info.command = "stats".into();
    let (resp, out) = t.r.handle_request(&["info".to_string()], Instant::now());
    assert!(resp.ok, "{resp:?}");
    assert!(out.contains(&Outcome::Info("stats".into())), "{out:?}");
    assert_eq!(t.fake().key_scope(), Some(crate::KeyScope::All));
    let now = Instant::now();
    t.r.set_info_text("cpu\t12%\nplain line\n\n", now);
    let info = t.r.info.as_ref().expect("the sheet is open");
    let rows: Vec<(&str, &str)> = info
        .rows
        .iter()
        .map(|r| (r.label.as_str(), r.value.as_str()))
        .collect();
    assert_eq!(rows, [("cpu", "12%"), ("", "plain line")]);
    // It refreshes: the next run is due, and the timer asks for it once.
    let due = info.next.expect("a refresh is scheduled");
    assert!(t.r.next_due().is_some_and(|d| d <= due));
    let out = t.r.on_timer(due);
    assert!(out.contains(&Outcome::Info("stats".into())), "{out:?}");
    assert!(!t.r.on_timer(due).contains(&Outcome::Info("stats".into())));

    let d = t.key(RawKeyEvent::Down {
        keycode: 0,
        mods: Mods::default(),
        repeat: false,
    });
    assert_eq!(d, KeyDisposition::Swallow);
    t.drain();
    assert!(t.r.info.is_none());
    // Output that arrives after the sheet closed is dropped.
    t.r.set_info_text("late\t1", Instant::now());
    assert!(t.r.info.is_none());
}

/// An open info sheet for `stats`, refreshed every second, and the time
/// it opened (its first run went out then).
fn info_open() -> (T, Instant) {
    let (mut t, _h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    t.r.cfg.info.command = "stats".into();
    t.r.cfg.info.refresh_ms = 1000;
    let t0 = Instant::now();
    let (resp, out) = t.r.handle_request(&["info".to_string()], t0);
    assert!(resp.ok, "{resp:?}");
    assert_eq!(runs(&out), 1);
    (t, t0)
}

fn runs(out: &[Outcome]) -> usize {
    out.iter()
        .filter(|o| matches!(o, Outcome::Info(c) if c == "stats"))
        .count()
}

#[test]
fn info_refreshes_once_a_second_from_the_start_of_each_run() {
    let (mut t, t0) = info_open();
    let ms = Duration::from_millis;
    // A quick command: the next run is due a second after this one
    // started, not a second after it answered.
    t.r.set_info_text("cpu\t10%", t0 + ms(300));
    assert_eq!(t.r.info.as_ref().unwrap().next, Some(t0 + ms(1000)));
    assert!(t.r.next_due().is_some_and(|d| d <= t0 + ms(1000)));
    assert_eq!(runs(&t.r.on_timer(t0 + ms(999))), 0);
    assert_eq!(runs(&t.r.on_timer(t0 + ms(1000))), 1);
    // A slow one (3 s) is not run again at once, nor twice while it runs.
    for at in [1500, 2000, 3000, 3900] {
        assert_eq!(runs(&t.r.on_timer(t0 + ms(at))), 0, "at {at} ms");
    }
    t.r.set_info_text("cpu\t20%", t0 + ms(4000));
    assert_eq!(t.r.info.as_ref().unwrap().next, Some(t0 + ms(4250)));
    assert_eq!(runs(&t.r.on_timer(t0 + ms(4250))), 1);
    // `refresh_ms = 0`: once.
    t.r.cfg.info.refresh_ms = 0;
    t.r.set_info_text("cpu\t30%", t0 + ms(4500));
    assert_eq!(t.r.info.as_ref().unwrap().next, None);
}

#[test]
fn info_never_runs_while_hidden_and_never_two_at_once() {
    let (mut t, t0) = info_open();
    let s = Duration::from_secs;
    t.r.set_info_text("cpu\t10%", t0 + s(1));
    t.ok("info");
    assert!(t.r.info.is_none(), "info toggles the sheet closed");
    // Hidden: no run is asked for, however long it stays so.
    for at in 2..60 {
        assert_eq!(runs(&t.r.on_timer(t0 + s(at))), 0);
    }
    // Reopened while a run is out (a hung command): no second run; its
    // answer, when it comes, is what the sheet shows.
    let out = t.r.handle_request(&["info".to_string()], t0 + s(60)).1;
    assert_eq!(runs(&out), 1);
    t.ok("info");
    let out = t.r.handle_request(&["info".to_string()], t0 + s(61)).1;
    assert_eq!(runs(&out), 0, "the first run is still out");
    assert_eq!(runs(&t.r.on_timer(t0 + s(62))), 0);
    t.r.set_info_text("cpu\t50%", t0 + s(63));
    assert_eq!(t.r.info.as_ref().unwrap().rows.len(), 1);
    // A run that never answers is given up after INFO_LOST and asked again.
    assert_eq!(runs(&t.r.on_timer(t0 + s(64))), 1);
    let lost = t0 + s(64) + super::INFO_LOST;
    assert!(t.r.next_due().is_some_and(|d| d <= lost));
    assert_eq!(runs(&t.r.on_timer(lost - s(1))), 0);
    assert_eq!(runs(&t.r.on_timer(lost)), 1);
}

#[test]
fn info_keeps_a_history_while_open_and_drops_it_on_close() {
    let (mut t, t0) = info_open();
    let s = Duration::from_secs;
    for i in 0..3u64 {
        t.r.on_timer(t0 + s(i));
        t.r.set_info_text(
            &format!("cpu\t{}%\ndisk\t5 / 10 GiB", 10 * (i + 1)),
            t0 + s(i),
        );
    }
    let info = t.r.info.as_ref().unwrap();
    assert_eq!(info.history.samples("cpu"), [0.1, 0.2, 0.3]);
    let c = t.r.info_content(info);
    let view = c.info.as_ref().expect("a graphical view");
    assert_eq!(view.bars.len(), 2);
    assert_eq!(view.bars[0].history.as_ref().unwrap().samples.len(), 3);
    assert!(view.bars[1].history.is_none());
    // The text rows (what macOS draws) are the lines as printed.
    let rows: Vec<(&str, &str)> = c
        .rows
        .iter()
        .map(|r| (r.key.as_str(), r.desc.as_str()))
        .collect();
    assert_eq!(rows, [("cpu", "30%"), ("disk", "5 / 10 GiB")]);
    // Closed and opened again: the history starts over.
    t.key(RawKeyEvent::Down {
        keycode: 0,
        mods: Mods::default(),
        repeat: false,
    });
    t.drain();
    assert!(t.r.info.is_none());
    t.r.handle_request(&["info".to_string()], t0 + s(10));
    t.r.set_info_text("cpu\t90%", t0 + s(10));
    let info = t.r.info.as_ref().unwrap();
    assert_eq!(info.history.samples("cpu"), [0.9]);
    // Before the first answer the sheet says it is waiting; after an
    // empty one, that the command printed nothing.
    t.ok("info");
    t.r.handle_request(&["info".to_string()], t0 + s(20));
    let c = t.r.info_content(t.r.info.as_ref().unwrap());
    assert_eq!(c.rows[0].desc, "…");
    t.r.set_info_text("\n\n", t0 + s(21));
    let c = t.r.info_content(t.r.info.as_ref().unwrap());
    assert_eq!(c.info.unwrap().plain[0].1, "the command printed nothing");
}

/// Two tiles on workspace 1 and a third alone on workspace 2, shown.
fn two_and_one() -> (T, Vec<WindowHandle>) {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.outlook", "outlook", 0.0),
            win("com.teams", "teams", 300.0),
            win("com.bruno", "bruno", 600.0),
        ],
    );
    t.focus(h[2]);
    t.ok("move-node-to-workspace 5");
    t.ok("workspace 5");
    assert_eq!(t.frame(h[2]), r(0.0, 0.0, W, H), "bruno has workspace 5");
    (t, h)
}

#[test]
fn a_hide_that_does_not_land_is_asked_again() {
    // Back on workspace 1, Bruno stayed in front of it: its parking write
    // answered success and changed nothing, and any frame read back after
    // a parking write was taken for done.
    let (mut t, h) = two_and_one();
    t.fake().set_behaviour(
        h[2],
        Behaviour {
            drop_writes: 1,
            ..Default::default()
        },
    );
    t.ok("workspace 1");
    let mons = [r(0.0, 0.0, W, H), r(W, 0.0, W, H)];
    assert!(
        is_parked(&t.frame(h[2]), &mons),
        "bruno is hidden: {:?}",
        t.frame(h[2])
    );
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[1]), r(500.0, 0.0, 500.0, H));
}

#[test]
fn a_hide_that_errors_is_tried_again() {
    let (mut t, h) = two_and_one();
    t.fake().set_behaviour(
        h[2],
        Behaviour {
            error_writes: 1,
            ..Default::default()
        },
    );
    t.ok("workspace 1");
    let mons = [r(0.0, 0.0, W, H), r(W, 0.0, W, H)];
    assert!(
        is_parked(&t.frame(h[2]), &mons),
        "bruno is hidden: {:?}",
        t.frame(h[2])
    );
}

#[test]
fn a_window_with_a_known_minimum_is_still_checked_when_hidden() {
    // A refused size skips the read-back of later writes, which is right
    // for a size and wrong for a hide.
    let (mut t, h) = two_and_one();
    let id = t.r.by_handle[&h[2]];
    t.r.wins[id].learned.min = Size { w: W, h: 0.0 };
    t.r.wins[id].w.stubborn = Some(Size { w: W, h: 0.0 });
    t.fake().set_behaviour(
        h[2],
        Behaviour {
            drop_writes: 1,
            ..Default::default()
        },
    );
    t.ok("workspace 1");
    let mons = [r(0.0, 0.0, W, H), r(W, 0.0, W, H)];
    assert!(
        is_parked(&t.frame(h[2]), &mons),
        "bruno is hidden: {:?}",
        t.frame(h[2])
    );
}

/// A monitor with a menu bar: its visible area is not its whole frame,
/// so only native fullscreen covers the whole frame.
fn mon_bar(uuid: &str, x: f64) -> MonitorInfo {
    MonitorInfo {
        visible: Rect::new(x, 25.0, W, H - 25.0),
        ..mon(uuid, x)
    }
}

#[test]
fn native_fullscreen_is_seen_although_the_app_no_longer_lists_the_window() {
    // From the desktop, an app's window list leaves out a window on its
    // own fullscreen Space. Looked up there, the window was never found:
    // it stayed a tile the size of the monitor, a hole in the desktop,
    // and the keys acted on a layout nobody could see.
    let (f, h) = fake_with(
        vec![mon_bar("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let mut t = start(f, cfg(), None);
    // The frame event comes while a write of ours is still being checked
    // (the app has not answered it yet).
    t.focus(h[0]);
    t.fake().set_behaviour(
        h[0],
        Behaviour {
            drop_writes: 1,
            ..Default::default()
        },
    );
    let (_, o) =
        t.r.handle_request(&["resize".into(), "width".into(), "+50".into()], t.now);
    t.out.extend(o);
    t.fake()
        .set_native_fullscreen(h[0], true, r(0.0, 0.0, W, H));
    t.pump();
    let id = t.r.by_handle[&h[0]];
    assert_eq!(
        t.r.wins[id].w.kind,
        WindowKind::NativeFullscreen,
        "seen on the event, not seconds later on a rescan"
    );
    t.settle();
    assert_eq!(
        t.frame(h[1]),
        r(0.0, 25.0, W, H - 25.0),
        "b has the desktop"
    );
    // Behind the fullscreen Space, b is off screen; that is not hidden.
    t.elapse(super::APP_SCAN_EVERY);
    t.elapse(super::APP_SCAN_EVERY);
    t.elapse(super::APP_SCAN_EVERY);
    assert!(!t.r.wins[t.r.by_handle[&h[1]]].w.hidden, "b is not hidden");
    t.fake()
        .set_native_fullscreen(h[0], false, r(100.0, 100.0, 300.0, 300.0));
    t.settle();
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Tiled);
    assert_eq!(t.order().len(), 2);
}

#[test]
fn a_missed_fullscreen_event_is_caught_on_the_rescan() {
    let (f, h) = fake_with(
        vec![mon_bar("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let mut t = start(f, cfg(), None);
    t.fake()
        .set_native_fullscreen(h[0], true, r(0.0, 0.0, W, H));
    // The move and resize events never arrive.
    t.fake().take_events();
    let id = t.r.by_handle[&h[0]];
    t.r.wins[id].w.frame = r(0.0, 0.0, W, H);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.r.wins[id].w.kind, WindowKind::NativeFullscreen);
    assert_eq!(t.frame(h[1]), r(0.0, 25.0, W, H - 25.0));
}

#[test]
fn keys_act_from_a_native_fullscreen_window() {
    // Focus on a window in native fullscreen: a direction found no
    // neighbour on its own Space and every key looked dead.
    let (f, h) = fake_with(
        vec![mon_bar("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let mut t = start(f, cfg(), None);
    t.fake()
        .set_native_fullscreen(h[0], true, r(0.0, 0.0, W, H));
    t.settle();
    t.focus(h[0]);
    assert_eq!(t.focused(), Some(h[0]));
    t.calls();
    t.ok("focus left");
    assert_eq!(t.focused(), Some(h[1]), "back to the workspace's tile");
    assert!(t.calls().contains(&FakeCall::Raise(h[1])));
    // `workspace 1` is a no-op on the desktop; from fullscreen it brings
    // the desktop back.
    t.focus(h[0]);
    t.calls();
    t.ok("workspace 1");
    assert!(t.calls().contains(&FakeCall::Raise(h[1])));
}

#[test]
fn a_hidden_window_leaves_the_layout_and_rejoins_when_shown() {
    // Cmd-H, or Teams' close button that only puts the window away: no
    // AX event says so, the window server still lists it, and as a tile
    // it was a hole half the monitor wide.
    let (mut t, h) = setup(
        vec![mon_bar("m1", 0.0)],
        &[
            win("com.outlook", "outlook", 0.0),
            win("com.teams", "teams", 400.0),
        ],
    );
    t.fake().set_hidden(h[1], true);
    t.elapse(super::APP_SCAN_EVERY);
    assert_eq!(t.frame(h[0]).w, 500.0, "one look is not enough");
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(
        t.frame(h[0]),
        r(0.0, 25.0, W, H - 25.0),
        "outlook has the monitor"
    );
    assert_eq!(t.order(), vec!["outlook"]);
    let listed = t.run("list-windows --all").stdout;
    assert!(
        listed
            .lines()
            .any(|l| l.contains("teams") && l.ends_with(" hidden")),
        "{listed}"
    );
    t.fake().set_hidden(h[1], false);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.order().len(), 2);
    assert_eq!(t.frame(h[0]).w, 500.0);
    // Cmd-Tab to it brings it back at once.
    t.fake().set_hidden(h[1], true);
    t.elapse(super::APP_SCAN_EVERY);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.order(), vec!["outlook"]);
    t.fake().set_hidden(h[1], false);
    t.focus(h[1]);
    assert_eq!(t.order().len(), 2);
    assert_eq!(t.frame(h[1]).w, 500.0);
}

#[test]
fn the_log_names_apps_by_bundle_and_never_carries_titles_or_typing() {
    // A title is a document name, a URL, a mail subject; a key passed
    // through is the user's typing. Neither belongs in a log file.
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let buf = Buf::default();
    let sink = buf.clone();
    let sub = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || sink.clone())
        .finish();
    // With one dispatcher registered, tracing-core asks a callsite's
    // interest of whichever thread reaches it first; a parallel test's
    // thread (no subscriber) then caches "never" for good and the chord
    // below goes unlogged (1 run in 3 on megabox). A second one, alive for
    // the test, makes it ask every live dispatcher, ours included.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    tracing::subscriber::with_default(sub, || {
        let (mut t, h) = setup(
            vec![mon_bar("m1", 0.0)],
            &[
                win("com.outlook", "Re: offer letter", 0.0),
                win("com.teams", "Standup with the board", 400.0),
            ],
        );
        t.fake().set_hidden(h[1], true);
        t.elapse(super::APP_SCAN_EVERY);
        t.elapse(super::APP_SCAN_EVERY);
        t.fake().set_hidden(h[1], false);
        t.elapse(super::APP_SCAN_EVERY);
        t.key(down(K_X, Mods::default()));
        t.key(down(K_H, alt()));
        t.drain();
    });
    let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("com.teams"), "{log}");
    for secret in ["offer letter", "Standup", "keycode: 7"] {
        assert!(!log.contains(secret), "{secret} in:\n{log}");
    }
    assert!(
        log.contains("keycode: 4"),
        "our own chord is still traced:\n{log}"
    );
}

#[test]
fn live_restore_finds_a_missed_window_of_a_running_app() {
    // Outlook shows its Inbox again without a create event. Matched only
    // against the windows already managed, the Inbox's slot waited out
    // the timeout and the neighbour then took the whole monitor.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.outlook", "Inbox", 0.0),
            win("com.shell", "shell", 400.0),
        ],
    );
    let snap = t.r.snapshot();
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    t.fake().remove_window(h[0]);
    t.settle();
    assert_eq!(t.order(), ["shell"]);
    t.fake()
        .add_window(pid, "Inbox", r(0.0, 100.0, 300.0, 300.0));
    t.fake().take_events();
    let o = t.r.restore(snap, t.now);
    t.out.extend(o);
    t.settle();
    assert_eq!(t.order(), ["Inbox", "shell"]);
    t.elapse(Duration::from_secs(61));
    assert_eq!(t.order(), ["Inbox", "shell"], "nothing left to give up on");
}

#[test]
fn a_hidden_window_shown_during_a_restore_takes_its_slot() {
    // Teams' close button only puts the window away. Out of the layout
    // when the profile was restored, it came back after the focused
    // window, its saved slot expired, and the split was lost.
    let (mut t, h) = setup(
        vec![mon_bar("m1", 0.0)],
        &[
            win("com.teams", "teams", 0.0),
            win("com.outlook", "outlook", 400.0),
        ],
    );
    let snap = t.r.snapshot();
    t.fake().set_hidden(h[0], true);
    t.elapse(super::APP_SCAN_EVERY);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.order(), ["outlook"]);
    let o = t.r.restore(snap, t.now);
    t.out.extend(o);
    t.settle();
    assert_eq!(t.order(), ["?", "outlook"], "teams' slot waits for it");
    t.fake().set_hidden(h[0], false);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.order(), ["teams", "outlook"]);
    assert!(t.r.restore.is_none(), "the session is done");
}

/// a and b tile workspace 1; c is alone on workspace 2; a goes native
/// fullscreen while focused.
fn native_fullscreen_on_ws1() -> (T, Vec<WindowHandle>) {
    let (f, h) = fake_with(
        vec![mon_bar("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 400.0),
            win("com.c", "c", 600.0),
        ],
    );
    let mut t = start(f, cfg(), None);
    t.focus(h[2]);
    t.ok("move-node-to-workspace 2");
    t.ok("workspace 1");
    t.focus(h[0]);
    t.fake()
        .set_native_fullscreen(h[0], true, r(0.0, 0.0, W, H));
    t.settle();
    assert_eq!(
        t.r.wins[t.r.by_handle[&h[0]]].w.kind,
        WindowKind::NativeFullscreen
    );
    (t, h)
}

#[test]
fn coming_back_to_a_workspace_brings_its_fullscreen_window_back() {
    // From a's fullscreen Space to workspace 2 and back: b was raised
    // instead, the desktop came forward, and only the mouse found a.
    let (mut t, h) = native_fullscreen_on_ws1();
    t.ok("workspace 2");
    assert_eq!(t.focused(), Some(h[2]));
    t.calls();
    t.ok("workspace 1");
    assert_eq!(t.focused(), Some(h[0]));
    let calls = t.calls();
    assert!(calls.contains(&FakeCall::Raise(h[0])), "{calls:?}");
    assert!(!calls.contains(&FakeCall::Raise(h[1])), "{calls:?}");
    // Going to the desktop from fullscreen still works, and once a tile
    // was focused, the workspace's front is that tile.
    t.ok("workspace 1");
    assert_eq!(t.focused(), Some(h[1]));
    t.ok("workspace 2");
    t.calls();
    t.ok("workspace 1");
    assert_eq!(t.focused(), Some(h[1]));
    assert!(!t.calls().contains(&FakeCall::Raise(h[0])));
}

#[test]
fn a_fullscreen_space_sliding_in_does_not_hand_focus_to_the_window_left() {
    // Cmd-Tab to an app on its fullscreen Space: for the moment the Space
    // takes to slide in, the window server's front window is still the
    // tile left behind. Taken for focus, the next chord moved that tile.
    let (mut t, h) = native_fullscreen_on_ws1();
    t.ok("workspace 2");
    assert_eq!(t.focused(), Some(h[2]));
    t.fake().activate_mid_space_switch(h[0]);
    t.settle();
    assert_eq!(t.focused(), Some(h[0]));
}

#[test]
fn moving_a_fullscreen_window_brings_it_out_onto_the_workspace() {
    // Its workspace's name changed and nothing on screen did: the window
    // stayed on its fullscreen Space.
    let (mut t, h) = native_fullscreen_on_ws1();
    t.calls();
    t.ok("move-node-to-workspace 2");
    assert!(t.calls().contains(&FakeCall::SetFullscreen(h[0], false)));
    let id = t.r.by_handle[&h[0]];
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Tiled);
    assert_eq!(t.r.ws_name(t.r.wins[id].ws), "2");
    assert!(
        is_parked(&t.frame(h[0]), &[r(0.0, 0.0, W, H)]),
        "on a hidden workspace"
    );
    assert_eq!(t.order(), ["b"]);
    t.ok("workspace 2");
    assert_eq!(t.order(), ["c", "a"]);
    assert_eq!(t.frame(h[0]).w, 500.0);
}

#[test]
fn moving_a_fullscreen_window_and_following_it_keeps_it_focused() {
    let (mut t, h) = native_fullscreen_on_ws1();
    t.ok("move-node-to-workspace --focus-follows-window 2");
    assert_eq!(t.focused(), Some(h[0]));
    assert_eq!(t.order(), ["c", "a"]);
}

#[test]
fn a_window_shown_without_a_create_event_is_picked_up() {
    // Outlook brings its Inbox back without a create event; a window
    // on the desktop is missed by a scan made from a fullscreen Space.
    // Nothing looked for either again: the window stayed unmanaged, and
    // no key reached it.
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.outlook", "mail", 0.0)]);
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let inbox = t
        .fake()
        .add_window(pid, "Inbox", r(400.0, 100.0, 300.0, 300.0));
    t.fake().take_events();
    t.elapse(super::APP_SCAN_EVERY);
    assert!(
        !t.r.by_handle.contains_key(&inbox),
        "one sighting: its create event may still be on its way"
    );
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.order(), ["mail", "Inbox"]);
    assert_eq!(t.frame(inbox).w, 500.0);
}

#[test]
fn an_app_is_asked_once_about_a_window_that_is_not_ours() {
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let panel = t.fake().add_panel(pid, r(400.0, 100.0, 200.0, 100.0));
    t.settle();
    assert!(!t.r.by_handle.contains_key(&panel));
    let before = t.fake().window_scans();
    for _ in 0..5 {
        t.elapse(super::APP_SCAN_EVERY);
    }
    assert_eq!(t.fake().window_scans() - before, 1);
}

// ---- the window server's word on where a window is ---------------------------

#[test]
fn a_window_back_on_screen_without_a_word_is_hidden_again() {
    // Chrome in front of one of workspace 1's two tiles after a switch:
    // its hide was answered and read back as done, and it was on screen
    // all the same. Nothing looked again until the next switch.
    let (mut t, h) = two_and_one();
    t.ok("workspace 1");
    let mons = [r(0.0, 0.0, W, H), r(W, 0.0, W, H)];
    assert!(is_parked(&t.frame(h[2]), &mons));
    t.fake().move_silently(h[2], r(0.0, 0.0, W, H));
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert!(
        is_parked(&t.frame(h[2]), &mons),
        "bruno is hidden again: {:?}",
        t.frame(h[2])
    );
    // And the other way: a tile of the workspace showing that is parked.
    let parked = t.frame(h[2]);
    t.fake().move_silently(h[0], parked);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H), "outlook is back");
}

// ---- native fullscreen across a save, a restore and a change of desk ---------

fn saved_titles(s: &SavedState, ws: &str) -> Vec<String> {
    fn walk(n: &SavedNode, out: &mut Vec<String>) {
        match n {
            SavedNode::Window { window, .. } => out.push(window.title.clone()),
            SavedNode::Container { children, .. } => children.iter().for_each(|c| walk(c, out)),
        }
    }
    let mut out = Vec::new();
    for m in &s.monitors {
        for w in m.workspaces.iter().filter(|w| w.name == ws) {
            walk(&w.root, &mut out);
        }
    }
    out
}

#[test]
fn a_fullscreen_window_is_saved_and_a_restore_brings_it_out_into_its_slot() {
    // Saved while a was in fullscreen, the profile had never heard of
    // it; restored, a stayed on a Space of its own, wherever macOS had
    // put that.
    let (mut t, h) = native_fullscreen_on_ws1();
    let snap = t.r.snapshot();
    assert_eq!(saved_titles(&snap, "1"), ["b", "a"]);
    t.ok("workspace 2");
    t.calls();
    let out = t.r.restore(snap, t.now);
    t.out.extend(out);
    t.settle();
    assert!(t.calls().contains(&FakeCall::SetFullscreen(h[0], false)));
    let id = t.r.by_handle[&h[0]];
    assert_eq!(t.r.wins[id].w.kind, WindowKind::Tiled);
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.frame(h[1]), r(0.0, 25.0, 500.0, H - 25.0));
    assert_eq!(t.frame(h[0]), r(500.0, 25.0, 500.0, H - 25.0));
    assert!(t.r.restore.is_none(), "nothing is still waited for");
}

#[test]
fn a_change_of_desk_brings_fullscreen_windows_onto_the_desktop() {
    // Undocked with c in fullscreen on the monitor that left: its Space
    // went somewhere only Mission Control finds, and the desk's layout
    // had no slot for it when the dock came back.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", 1200.0)],
    );
    let home = tatami_state::desk_id_of(&["m1", "m2"]);
    t.focus(h[1]);
    // (Alone on a monitor with no menu bar its frame does not change;
    // the rescan sees it.)
    t.fake().set_native_fullscreen(h[1], true, r(W, 0.0, W, H));
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    let c = t.r.by_handle[&h[1]];
    assert_eq!(t.r.wins[c].w.kind, WindowKind::NativeFullscreen);
    t.calls();

    t.elapse(super::DESK_FILE_AFTER);
    t.replug(vec![mon("m1", 0.0)]);
    assert!(t.calls().contains(&FakeCall::SetFullscreen(h[1], false)));
    assert_eq!(t.r.wins[c].w.kind, WindowKind::Tiled);
    // m2's workspace came over whole, and holds the window in use: it is
    // the one m1 shows.
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H), "c is a tile on m1");
    assert!(is_parked(&t.frame(h[0]), &[r(0.0, 0.0, W, H)]));
    assert_ne!(t.ws_of(h[0]), t.ws_of(h[1]), "nothing merged");
    let filed = t
        .out
        .iter()
        .find_map(|o| match o {
            Outcome::DeskChanged { from, saved, .. } if from == &home => saved.clone(),
            _ => None,
        })
        .expect("desk change filed");
    assert_eq!(filed.monitors[1].workspaces.len(), 1);
    assert_eq!(
        filed.monitors[1].workspaces[0].root.window_count(),
        1,
        "c is filed where it was"
    );

    // Docked again, in fullscreen again (on m1 this time), behind a lock:
    // the first ask is not answered. The slot waits.
    // (Alone on m1 its frame does not change either; the rescan sees it.)
    t.fake()
        .set_native_fullscreen(h[1], true, r(0.0, 0.0, W, H));
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.r.wins[c].w.kind, WindowKind::NativeFullscreen);
    t.fake().set_behaviour(
        h[1],
        Behaviour {
            invalid: 4,
            ..Default::default()
        },
    );
    t.replug(vec![mon("m1", 0.0), mon("m2", W)]);
    let out = t.r.restore_desk(*filed, false, t.now);
    t.out.extend(out);
    t.settle();
    assert_eq!(t.r.wins[c].w.kind, WindowKind::NativeFullscreen);
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a has m1");
    assert!(t.r.restore.is_some(), "c's slot is kept");
    for _ in 0..3 {
        t.elapse(super::APP_SCAN_EVERY);
        t.settle();
    }
    assert_eq!(t.r.wins[c].w.kind, WindowKind::Tiled);
    assert_eq!(t.frame(h[1]), r(W, 0.0, W, H), "c is back on m2");
    assert!(t.r.restore.is_none());
}

#[test]
fn a_window_that_will_not_leave_fullscreen_gives_its_slot_up() {
    let (mut t, h) = native_fullscreen_on_ws1();
    let snap = t.r.snapshot();
    t.fake().set_behaviour(
        h[0],
        Behaviour {
            invalid: u8::MAX,
            ..Default::default()
        },
    );
    let out = t.r.restore(snap, t.now);
    t.out.extend(out);
    t.settle();
    assert!(t.r.restore.is_some());
    for _ in 0..=super::LEAVE_FULLSCREEN_TRIES {
        t.elapse(super::APP_SCAN_EVERY);
        t.settle();
    }
    assert!(t.r.restore.is_none(), "the slot is not kept for ever");
    assert_eq!(
        t.frame(h[1]),
        r(0.0, 25.0, W, H - 25.0),
        "b has the desktop"
    );
}

// ---- tiles never overlap -------------------------------------------------------

#[test]
fn a_slow_app_that_resizes_late_lands_without_a_false_minimum() {
    // Teams, Zoom or a busy Outlook move a window at once and resize it
    // a few hundred milliseconds later. Judged at the second read-back,
    // the old size was taken for a minimum, and the layout made room for
    // it: the neighbours shrank or were overlapped.
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.outlook", "outlook", 0.0)]);
    let pid = t.fake().add_app("com.teams", "Teams");
    t.pump();
    let n = t
        .fake()
        .add_window(pid, "meeting", r(10.0, 10.0, 800.0, 600.0));
    t.fake().set_behaviour(
        n,
        Behaviour {
            size_after: Some(Duration::from_millis(300)),
            ..Behaviour::default()
        },
    );
    t.settle();
    let id = t.r.by_handle[&n];
    assert_eq!(t.r.wins[id].w.stubborn, None, "no minimum learned");
    assert_eq!(t.frame(n), r(500.0, 0.0, 500.0, H), "it landed in its slot");
    assert_eq!(
        t.frame(h[0]),
        r(0.0, 0.0, 500.0, H),
        "outlook keeps its half"
    );
    assert!(!t.r.tx_pending());
}

#[test]
fn a_stubborn_window_whose_write_is_dropped_is_written_again() {
    // A window with a known minimum was written once and never checked:
    // when its app dropped the write, the expectation stood, every later
    // layout skipped it, and it overlapped its new neighbour for good.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.teams", "teams", 400.0)],
    );
    f.set_behaviour(
        h[1],
        Behaviour {
            min_size: Some(Size { w: 700.0, h: 0.0 }),
            ..Behaviour::default()
        },
    );
    let mut t = start(f, cfg(), None);
    assert_eq!(t.frame(h[1]), r(300.0, 0.0, 700.0, H));
    t.fake().set_behaviour(
        h[1],
        Behaviour {
            min_size: Some(Size { w: 700.0, h: 0.0 }),
            drop_writes: 1,
            ..Behaviour::default()
        },
    );
    t.focus(h[1]);
    t.ok("move left");
    assert_eq!(t.frame(h[0]), r(700.0, 0.0, 300.0, H), "a moved over");
    assert_eq!(t.frame(h[1]).x, 300.0, "teams dropped the write");
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(
        t.frame(h[1]),
        r(0.0, 0.0, 700.0, H),
        "asked again, it lands"
    );
}

#[test]
fn an_app_that_resizes_its_window_without_an_event_is_put_back() {
    // No frame event came: only the window server's frame says so.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.zoom", "zoom", 400.0)],
    );
    t.fake().move_silently(h[1], r(500.0, 0.0, 300.0, 400.0));
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.frame(h[1]), r(500.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
}

// ---- an app's own full screen ------------------------------------------------

const FULL: Rect = Rect {
    x: 0.0,
    y: 0.0,
    w: W,
    h: H,
};

/// Two tiles on a monitor with a menu bar, the first one's app about to
/// make it cover the whole monitor itself, as Ply's full screen does
/// (Control-Command-F): no `AXFullScreen`, the desktop's Space, and its
/// writes fail while it is so.
fn ply_and_b() -> (T, Vec<WindowHandle>) {
    let (f, h) = fake_with(
        vec![mon_bar("m1", 0.0)],
        &[win("com.ply", "ply", 0.0), win("com.b", "b", 400.0)],
    );
    let mut t = start(f, cfg(), None);
    t.focus(h[0]);
    assert_eq!(t.frame(h[0]), r(0.0, 25.0, 500.0, H - 25.0));
    assert_eq!(t.frame(h[1]), r(500.0, 25.0, 500.0, H - 25.0));
    (t, h)
}

fn enter_app_full_screen(t: &mut T, h: WindowHandle) {
    t.fake().app_set_frame(h, FULL);
    t.fake().set_behaviour(
        h,
        Behaviour {
            error_writes: u8::MAX,
            ..Behaviour::default()
        },
    );
    t.settle();
}

fn app_full(t: &T, h: WindowHandle) -> bool {
    t.r.wins[t.r.by_handle[&h]].app_full
}

#[test]
fn an_app_s_own_full_screen_is_left_alone() {
    // 2026-11-25: Ply's full screen looked right until the next key;
    // then the tile was "out of its slot", its position write landed
    // (the outer gap) and its size write failed, every 9 s for good.
    let (mut t, h) = ply_and_b();
    let b = t.frame(h[1]);
    t.calls();
    enter_app_full_screen(&mut t, h[0]);
    // Keys, focus, rescans.
    t.key(RawKeyEvent::Flags { mods: alt() });
    t.key(down(K_H, alt()));
    t.drain();
    t.focus(h[1]);
    t.focus(h[0]);
    // A command that lays the workspace out again, slots unchanged.
    t.ok("balance-sizes");
    for _ in 0..4 {
        t.elapse(super::APP_SCAN_EVERY);
        t.settle();
    }
    let calls = t.calls();
    assert_eq!(set_frames(&calls, h[0]), vec![], "no write to ply");
    assert_eq!(set_frames(&calls, h[1]), vec![], "b is not moved");
    assert_eq!(t.frame(h[0]), FULL);
    assert_eq!(t.frame(h[1]), b);
    assert!(!t.r.tx_pending());
    let id = t.r.by_handle[&h[0]];
    assert!(!t.r.wins[id].relay && t.r.wins[id].missed == 0);
    assert_eq!(t.order(), ["ply", "b"], "its slot is kept");
    assert!(app_full(&t, h[0]));
    let rows = t.run("list-windows --json").data.expect("json data");
    assert_eq!(rows[0]["kind"], "app-fullscreen");
    assert_eq!(rows[1]["kind"], "tiled");
}

#[test]
fn an_app_s_own_full_screen_missed_by_its_event_is_left_alone_too() {
    let (mut t, h) = ply_and_b();
    t.fake().move_silently(h[0], FULL);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert!(app_full(&t, h[0]));
    assert_eq!(set_frames(&t.calls(), h[0]), vec![]);
    assert_eq!(t.frame(h[0]), FULL);
}

#[test]
fn leaving_an_app_s_own_full_screen_lays_the_tile_out_in_its_slot() {
    let (mut t, h) = ply_and_b();
    let (a, b) = (t.frame(h[0]), t.frame(h[1]));
    enter_app_full_screen(&mut t, h[0]);
    t.fake().set_behaviour(h[0], Behaviour::default());
    t.calls();
    // Ply puts back the frame it had before, give or take.
    t.fake().app_set_frame(h[0], r(2.0, 30.0, 490.0, 760.0));
    t.settle();
    assert!(!app_full(&t, h[0]));
    assert_eq!(
        set_frames(&t.calls(), h[0]).len(),
        1,
        "laid out on that event"
    );
    assert_eq!(t.frame(h[0]), a);
    assert_eq!(t.frame(h[1]), b);
    let rows = t.run("list-windows --json").data.expect("json data");
    assert_eq!(rows[0]["kind"], "tiled");
}

#[test]
fn an_app_s_own_full_screen_survives_a_trip_to_another_workspace() {
    let (mut t, h) = ply_and_b();
    enter_app_full_screen(&mut t, h[0]);
    t.fake().set_behaviour(h[0], Behaviour::default());
    t.ok("workspace 2");
    let mons = [FULL];
    assert!(is_parked(&t.frame(h[0]), &mons));
    t.ok("workspace 1");
    assert_eq!(t.frame(h[0]), FULL, "back on the whole monitor");
    assert!(app_full(&t, h[0]));
}

#[test]
fn a_tile_filling_the_visible_frame_is_not_full_screen_and_is_put_back() {
    // The menu bar shows: the app zoomed its window, which is a tile
    // out of its slot like any other.
    let (mut t, h) = ply_and_b();
    let a = t.frame(h[0]);
    t.fake().app_set_frame(h[0], r(0.0, 25.0, W, H - 25.0));
    t.settle();
    assert!(!app_full(&t, h[0]));
    assert_eq!(t.frame(h[0]), a);
}

#[test]
fn a_tile_the_layout_gave_a_whole_monitor_is_laid_out_as_ever() {
    // No menu bar, no gaps: one tile is the whole monitor by our own
    // doing, and so is our `fullscreen`. Neither is the app's.
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    assert_eq!(t.frame(h[0]), FULL);
    t.fake().app_set_frame(h[0], FULL);
    t.settle();
    assert!(!app_full(&t, h[0]));
    let pid = t.fake().add_app("com.b", "b");
    t.pump();
    let n = t.fake().add_window(pid, "b", r(10.0, 10.0, 100.0, 100.0));
    t.settle();
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
    assert_eq!(t.frame(n), r(500.0, 0.0, 500.0, H));
    t.focus(h[0]);
    t.ok("fullscreen");
    assert_eq!(t.frame(h[0]), FULL);
    t.fake().app_set_frame(h[0], FULL);
    t.settle();
    assert!(!app_full(&t, h[0]));
    t.ok("fullscreen off");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
}

#[test]
fn a_tile_the_user_drags_over_the_whole_monitor_is_a_drag() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.fake().user_set_frame(h[0], FULL);
    t.pump();
    t.fake().set_mouse_down(false);
    t.settle();
    assert!(!app_full(&t, h[0]));
    // Dropped with its centre on b's edge: the two swap, as a drag does.
    assert_eq!(t.frame(h[0]), r(500.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, 500.0, H));
}

#[test]
fn an_app_resizing_its_tile_over_a_neighbour_does_not_swap_but_a_drag_does() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.teams", "teams", 0.0),
            win("com.zoom", "zoom", 500.0),
        ],
    );
    let (a, b) = (t.frame(h[0]), t.frame(h[1]));
    // Teams grows its own window so its centre is over Zoom's half.
    t.fake().app_set_frame(h[0], r(300.0, 0.0, 700.0, H));
    t.settle();
    assert_eq!(t.frame(h[0]), a, "laid out again, in its own slot");
    assert_eq!(t.frame(h[1]), b, "zoom stays put");
    // The user drags it there, button held: that swaps.
    t.fake().user_set_frame(h[0], r(600.0, 100.0, 300.0, 300.0));
    t.settle();
    assert_eq!(t.frame(h[0]), b);
    assert_eq!(t.frame(h[1]), a);
}

/// One tile, and a window of another app whose first `errors` writes fail
/// (an app still launching), past every retry.
fn a_window_that_errors_until_it_gives_up() -> (T, Vec<WindowHandle>, WindowHandle) {
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let pid = t.fake().add_app("com.zoom", "Zoom");
    t.pump();
    let n = t
        .fake()
        .add_window(pid, "zoom", r(10.0, 10.0, 100.0, 100.0));
    t.fake().set_behaviour(
        n,
        Behaviour {
            error_writes: u8::try_from(super::ERROR_RETRY.len()).unwrap(),
            ..Behaviour::default()
        },
    );
    // No sweep until the test asks for one: it would lay the window out
    // in the same tick as the give-up.
    t.r.next_app_scan = t.now + Duration::from_secs(60);
    t.settle();
    for d in super::ERROR_RETRY {
        t.elapse(d);
    }
    assert!(!t.r.tx_pending(), "given up");
    assert_eq!(t.frame(n), r(10.0, 10.0, 100.0, 100.0), "not placed yet");
    (t, h, n)
}

#[test]
fn a_window_that_errored_until_given_up_lands_on_the_sweep() {
    let (mut t, h, n) = a_window_that_errors_until_it_gives_up();
    let to_sweep = t.r.next_app_scan - t.now;
    t.elapse(to_sweep);
    t.settle();
    assert_eq!(t.frame(n), r(500.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
}

#[test]
fn a_window_that_errored_until_given_up_lands_on_its_next_focus() {
    let (mut t, _, n) = a_window_that_errors_until_it_gives_up();
    // No timers: the focus event alone.
    let o =
        t.r.on_platform_event(PlatformEvent::WindowFocused(n), t.now);
    t.out.extend(o);
    t.pump();
    assert_eq!(t.frame(n), r(500.0, 0.0, 500.0, H));
}

#[test]
fn a_stubborn_window_is_checked_so_a_dropped_write_is_not_taken_for_done() {
    // Without the sweep: the next layout of the same slot writes again,
    // since the one check found the window elsewhere. Unchecked, the
    // write stood as done and every layout after it skipped the window.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.teams", "teams", 400.0)],
    );
    f.set_behaviour(
        h[1],
        Behaviour {
            min_size: Some(Size { w: 700.0, h: 0.0 }),
            ..Behaviour::default()
        },
    );
    let mut t = start(f, cfg(), None);
    t.r.next_app_scan = t.now + Duration::from_secs(60);
    t.fake().set_behaviour(
        h[1],
        Behaviour {
            min_size: Some(Size { w: 700.0, h: 0.0 }),
            drop_writes: 1,
            ..Behaviour::default()
        },
    );
    t.focus(h[1]);
    t.ok("move left");
    assert_eq!(t.frame(h[1]).x, 300.0, "teams dropped the write");
    assert!(!t.r.tx_pending(), "checked, and given up on");
    t.ok("balance-sizes");
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, 700.0, H));
    assert_eq!(t.frame(h[0]), r(700.0, 0.0, 300.0, H));
}

#[test]
fn a_window_that_snaps_its_width_is_where_it_was_asked_to_be() {
    // A terminal floors its width to whole cells: 500 becomes 496, a
    // minimum of the width alone (its height was taken). Compared on
    // both dimensions at once, the window never matched its slot, and
    // the sweep wrote it again and again.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.term", "shell", 400.0)],
    );
    f.set_behaviour(
        h[1],
        Behaviour {
            grid: Some(8.0),
            ..Behaviour::default()
        },
    );
    let mut t = start_logged(f, cfg(), None);
    let id = t.r.by_handle[&h[1]];
    assert_eq!(t.r.wins[id].w.stubborn, None, "no minimum");
    assert_eq!(t.r.wins[id].w.max(), None, "a cell is no maximum");
    assert_eq!(t.r.wins[id].w.ceiling.short.w, 496.0);
    assert_eq!(t.frame(h[1]), r(500.0, 0.0, 496.0, H));
    assert_eq!(
        set_frames(&t.calls(), h[1]).len(),
        2,
        "the write and one retry; the layout with its minimum is already met"
    );
    for _ in 0..3 {
        t.elapse(super::APP_SCAN_EVERY);
        t.settle();
    }
    assert!(set_frames(&t.calls(), h[1]).is_empty(), "left alone");
    // Its slot grows: it is asked for the new width, and takes it.
    t.fake().remove_window(h[0]);
    t.settle();
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H));
}

// ---- named workspaces: layouts from before them, spread, pictures ----------

/// A workspace of `state.json` as 1.10.0 wrote it: no `keep`.
fn ws_1_10(name: &str, windows: &[(&str, &str)]) -> String {
    let children: Vec<String> = windows
        .iter()
        .map(|(bundle, title)| {
            format!(
                r#"{{"weight":1.0,"window":{{"bundle_id":"{bundle}","app":"{}","title":"{title}","subrole":"AXStandardWindow","pid":null,"cg_id":null,"size":null}}}}"#,
                bundle.replace("com.", "")
            )
        })
        .collect();
    format!(
        r#"{{"name":"{name}","root":{{"layout":"h_tiles","weight":1.0,"children":[{}]}},"floating":[],"focused":{}}}"#,
        children.join(","),
        if windows.is_empty() { "null" } else { "0" }
    )
}

/// 1.10.0's shape: each monitor its own numbered workspaces, the left
/// with ten (1…9 and 10, most of them empty), the right with its own 1,
/// 2 and 5.
fn state_1_10() -> SavedState {
    let left: Vec<String> = (1..=10)
        .map(|i| match i {
            1 => ws_1_10("1", &[("com.term", "shell")]),
            3 => ws_1_10("3", &[("com.chrome", "inbox"), ("com.chrome", "docs")]),
            n => ws_1_10(&n.to_string(), &[]),
        })
        .collect();
    let right = [
        ws_1_10("1", &[("com.slack", "general")]),
        ws_1_10("2", &[]),
        ws_1_10("5", &[("com.music", "radio")]),
    ];
    let json = format!(
        r#"{{"version":1,"saved_at":"2026-12-05T10:00:00Z","model":"per-monitor","focused_monitor":"m1",
"monitors":[
 {{"uuid":"m1","name":"Display m1","frame":{{"x":0.0,"y":0.0,"w":1000.0,"h":800.0}},"active":"1","workspaces":[{}]}},
 {{"uuid":"m2","name":"Display m2","frame":{{"x":1000.0,"y":0.0,"w":1000.0,"h":800.0}},"active":"1","workspaces":[{}]}}
]}}"#,
        left.join(","),
        right.join(",")
    );
    serde_json::from_str(&json).expect("1.10.0's state.json parses")
}

fn windows_1_10() -> Vec<Win> {
    vec![
        win("com.term", "shell", 0.0),
        win("com.chrome", "inbox", 200.0),
        win("com.chrome", "docs", 400.0),
        win("com.slack", "general", W + 100.0),
        win("com.music", "radio", W + 300.0),
    ]
}

/// Where the windows of `state_1_10` ended up: per window, its
/// workspace's name and whether it shows.
fn placed_1_10(t: &T, h: &[WindowHandle]) -> Vec<(String, bool)> {
    h.iter()
        .map(|&w| {
            let ws = t.ws_of(w);
            (t.r.ws_name(ws).to_string(), t.r.model.is_visible(ws))
        })
        .collect()
}

fn want_1_10() -> Vec<(String, bool)> {
    [
        ("1", true),
        ("3", false),
        ("3", false),
        ("2", true),
        ("5", false),
    ]
    .iter()
    .map(|(n, v)| (n.to_string(), *v))
    .collect()
}

#[test]
fn a_ten_workspace_state_from_1_10_starts_with_unique_names_and_no_empty_ones() {
    let (f, h) = fake_with(vec![mon("m1", 0.0), mon("m2", W)], &windows_1_10());
    let mut t = start(f, cfg(), Some(state_1_10()));
    // The right's 1 is called by the lowest number the left does not
    // use; the empty ones (2, 4…10 on the left, the right's 2) are gone.
    assert_eq!(placed_1_10(&t, &h), want_1_10());
    assert_eq!(
        workspaces(&mut t),
        [
            ws_row("1", 1, true, false),
            ws_row("3", 1, false, false),
            ws_row("2", 2, true, false),
            ws_row("5", 2, false, false),
        ]
    );
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "shell where it was");
    assert_eq!(t.frame(h[3]), r(W, 0.0, W, H), "slack where it was");
    assert_eq!(t.tiles_in(t.ws_of(h[1])), [h[1], h[2]], "chrome together");
    // An old numbered key binding still reaches what it reached.
    t.ok("workspace 3");
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, 500.0, H));
    // A hot swap from 1.10.0 hands the same layout over: nothing moves,
    // nothing is launched.
    let (f, h) = fake_with(vec![mon("m1", 0.0), mon("m2", W)], &windows_1_10());
    let now = Instant::now();
    f.set_now(now);
    let mut r = Reactor::new_with(f, cfg(), Some(state_1_10()), now, false);
    r.forget_pending();
    let launched = r
        .platform()
        .take_calls()
        .into_iter()
        .any(|c| matches!(c, FakeCall::Launch(_)));
    assert!(!launched);
    let mut t = T {
        r,
        now,
        out: Vec::new(),
    };
    t.settle();
    assert_eq!(placed_1_10(&t, &h), want_1_10());
}

#[test]
fn a_profile_or_desk_from_1_10_restores_under_unique_names() {
    // A named profile, an automatic one (the same file, under
    // `profiles/auto/`) and a desk all go through the same restore.
    for how in ["profile", "auto profile", "desk"] {
        let (mut t, h) = setup(vec![mon("m1", 0.0), mon("m2", W)], &windows_1_10());
        let out = match how {
            "desk" => t.r.restore_desk(state_1_10(), false, t.now),
            _ => t.r.restore(state_1_10(), t.now),
        };
        t.out.extend(out);
        t.settle();
        assert_eq!(placed_1_10(&t, &h), want_1_10(), "{how}");
        assert_eq!(workspaces(&mut t).len(), 4, "{how}");
        // Saved again, the names are the new ones, and kept as they are.
        let again = t.r.snapshot();
        let names: Vec<&str> = again
            .monitors
            .iter()
            .flat_map(|m| m.workspaces.iter().map(|w| w.name.as_str()))
            .collect();
        assert_eq!(names, ["1", "3", "2", "5"], "{how}");
        assert_eq!(again.monitors[1].active, "2", "{how}");
    }
}

#[test]
fn a_kept_workspace_survives_a_save_and_restart_empty() {
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    t.ok("workspace-new web");
    t.ok("workspace 1");
    let saved = t.r.snapshot();
    let web = &saved.monitors[0].workspaces[1];
    assert_eq!((web.name.as_str(), web.keep), ("web", true));
    let json = serde_json::to_string(&saved).unwrap();
    assert!(json.contains(r#""keep":true"#), "{json}");
    let (f, _) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg(), Some(serde_json::from_str(&json).unwrap()));
    let web = t.r.model.find("web").expect("still there, empty");
    assert!(t.r.model.is_kept(web));
    assert_eq!(
        workspaces(&mut t),
        [ws_row("1", 1, true, false), ws_row("web", 1, false, true)]
    );
}

#[test]
fn an_unplug_spread_leaves_a_named_workspace_whole() {
    // The laptop and one monitor; on the monitor, `web` (named) holds
    // three Chrome windows and its other workspace holds two tiles. Unplugged,
    // the unnamed one spreads as in 1.10.0, and web keeps its three.
    let (f, h) = fake_with(
        vec![mon("lap", 0.0), mon("w1", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.chrome", "c1", W),
            win("com.chrome", "c2", W + 300.0),
            win("com.chrome", "c3", W + 600.0),
        ],
    );
    let mut t = start(f, cfg(), None);
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.ok("rename-workspace 2 web");
    t.ok("workspace-new code");
    let e = t.open("com.e", "e", W + 100.0);
    let f2 = t.open("com.f", "f", W + 400.0);
    t.focus(e);
    let web = t.ws_of(h[1]);
    let code = t.ws_of(e);
    assert_eq!(t.tiles_in(code), [e, f2]);
    // `code` is named too; make an unnamed pair beside it.
    t.ok("rename-workspace code 7");
    let seven = t.r.model.find("7").unwrap();
    t.r.model.set_kept(seven, false);
    t.replug(vec![mon("lap", 0.0)]);
    assert_eq!(t.desk_change_spread(), Some(true));
    assert_eq!(t.tiles_in(web), [h[1], h[2], h[3]], "web stays whole");
    assert_eq!(t.r.ws_name(web), "web");
    assert_ne!(t.ws_of(e), t.ws_of(f2), "the unnamed pair is spread");
    assert_eq!(t.r.wins.len(), 6, "nothing lost");
}

/// The overview as the sheet lays it out (`sheet::compose`, what the X11
/// backend draws; macOS shows the same rows), for the owner to read
/// before this is merged. Printed with `--nocapture`.
fn picture(t: &T, what: &str) -> String {
    let c = t.r.overview_content();
    let (runs, _) = crate::sheet::compose(&c, 72, 40);
    let text: String = runs.iter().map(|(_, s)| s.as_str()).collect();
    let body = text
        .lines()
        .map(|l| format!("  │ {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("── {what}\n{body}\n")
}

fn desk_of_two() -> (T, Vec<WindowHandle>) {
    let lap = MonitorInfo {
        uuid: "lap".into(),
        name: "Built-in Retina Display".into(),
        frame: Rect::new(0.0, 0.0, W, H),
        visible: Rect::new(0.0, 0.0, W, H),
        is_main: true,
        builtin: true,
    };
    let dell = MonitorInfo {
        uuid: "dell".into(),
        name: "DELL U2720Q".into(),
        frame: Rect::new(W, 0.0, W, H),
        visible: Rect::new(W, 0.0, W, H),
        is_main: false,
        builtin: false,
    };
    let f = FakePlatform::new(vec![lap, dell]);
    let mail = f.add_app("com.apple.mail", "Mail");
    let chrome = f.add_app("com.google.Chrome", "Google Chrome");
    let mut h = vec![
        f.add_window(mail, "Inbox", r(0.0, 100.0, 300.0, 300.0)),
        f.add_window(chrome, "Pull requests", r(W, 100.0, 300.0, 300.0)),
        f.add_window(chrome, "Docs", r(W + 300.0, 100.0, 300.0, 300.0)),
    ];
    f.take_events();
    let mut c = cfg();
    c.rules = vec![Rule {
        app_id: Some("com.google.Chrome".into()),
        workspace: Some("web".into()),
        ..Rule::default()
    }];
    let mut t = start(f, c, None);
    let at = |t: &mut T, x: f64| t.fake().set_mouse(tatami_protocol::Point { x, y: 100.0 });
    at(&mut t, 100.0);
    t.ok("rename-workspace mail");
    t.ok("workspace-new notes");
    t.ok("workspace mail");
    at(&mut t, W + 100.0);
    t.ok("rename-workspace 2 web");
    t.ok("workspace-new code");
    let open = |t: &mut T, bundle: &str, name: &str, title: &str, x: f64| {
        let pid = t.fake().add_app(bundle, name);
        let w = t.fake().add_window(pid, title, r(x, 100.0, 300.0, 300.0));
        t.settle();
        w
    };
    let code = open(
        &mut t,
        "com.microsoft.VSCode",
        "Code",
        "main.rs — tatami",
        W + 100.0,
    );
    let term = open(
        &mut t,
        "com.mitchellh.ghostty",
        "Ghostty",
        "~/src",
        W + 500.0,
    );
    // A new Chrome window, opened while code shows: to web, quietly.
    let pr = t
        .fake()
        .add_window(chrome, "Issue 42", r(W + 200.0, 100.0, 300.0, 300.0));
    t.settle();
    t.focus(code);
    t.out.clear();
    h.extend([code, term, pr]);
    (t, h)
}

#[test]
fn the_overview_shows_named_workspaces_on_two_monitors() {
    let (mut t, h) = desk_of_two();
    let web = t.r.model.find("web").unwrap();
    assert_eq!(t.ws_of(h[5]), web, "the rule put Issue 42 in web");
    assert_eq!(t.visible_name("dell"), "code", "and nothing switched");
    let key = |code: u16, shift: bool| RawKeyEvent::Down {
        keycode: code,
        mods: Mods {
            shift,
            ..Mods::default()
        },
        repeat: false,
    };
    let mut pics = String::new();
    t.ok("overview");
    pics.push_str(&picture(
        &t,
        "alt+o: the monitor you are on open, the other one's workspaces by name",
    ));
    let (rows, _) = t.r.overview_rows();
    let text: Vec<String> = rows
        .iter()
        .map(|r| format!("{}|{}", r.key, r.desc))
        .collect();
    assert!(
        text.contains(&"▸|  1  Built-in Retina Display  (1)".to_string()),
        "{text:#?}"
    );
    assert!(text.contains(&"|    mail *  Mail".to_string()), "{text:#?}");
    assert!(
        text.contains(&"|    notes  (empty)".to_string()),
        "{text:#?}"
    );
    assert!(
        text.contains(&"▾|  2  DELL U2720Q ◆".to_string()),
        "{text:#?}"
    );
    assert!(text.contains(&"|    code *".to_string()), "{text:#?}");
    assert!(text.contains(&"|    web".to_string()), "{text:#?}");
    t.key(key(18, false)); // 1: the laptop open too
    pics.push_str(&picture(&t, "1: both monitors open"));
    t.key(key(53, false));
    t.drain();
    t.ok("overview");
    t.key(key(36, true)); // ⇧Enter on main.rs
    pics.push_str(&picture(
        &t,
        "shift+Enter on a window: where to? (the list is the workspaces)",
    ));
    for k in [13, 14] {
        t.key(key(k, false)); // w e
    }
    pics.push_str(&picture(&t, "typing narrows by name: `we`"));
    for k in [51, 51, 11, 31, 31, 40, 1] {
        t.key(key(k, false)); // ⌫⌫ b o o k s
    }
    pics.push_str(&picture(&t, "a name no workspace has: Enter makes it"));
    t.key(key(53, false)); // back to the outline
    t.key(key(44, false)); // `/`
    for k in [8, 31] {
        t.key(key(k, false)); // c o
    }
    pics.push_str(&picture(
        &t,
        "search `co`: the workspace `code` is a line to pick",
    ));
    t.key(key(53, false));
    t.drain();
    t.ok("workspace-new");
    let p = t.r.prompt.clone().unwrap();
    let c = t.r.prompt_content(&p);
    let (runs, _) = crate::sheet::compose(&c, 72, 40);
    let text: String = runs.iter().map(|(_, s)| s.as_str()).collect();
    pics.push_str(&format!(
        "── alt+shift+n: a new workspace here, and its name asked\n{}\n",
        text.lines()
            .map(|l| format!("  │ {l}"))
            .collect::<Vec<_>>()
            .join("\n")
    ));
    println!("{pics}");
    assert!(pics.contains("move Code to workspace:"), "{pics}");
}

#[test]
fn the_overview_makes_renames_and_deletes_workspaces() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.b", "b", W + 10.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    let key = |code: u16, shift: bool| RawKeyEvent::Down {
        keycode: code,
        mods: Mods {
            shift,
            ..Mods::default()
        },
        repeat: false,
    };
    // `+` on m2's header: a workspace there, its name asked.
    t.ok("overview");
    let m2 = t.mon_id("m2");
    let at =
        t.r.overview_items
            .iter()
            .position(|&i| i == OverviewItem::Monitor(m2))
            .unwrap();
    t.r.overview_sel = at;
    assert_eq!(t.key(key(24, true)), KeyDisposition::Swallow); // +
    t.drain();
    assert!(!t.r.overview, "the sheet asks instead");
    assert_eq!(t.visible_name("m2"), "3");
    for k in [37, 34, 0, 37] {
        t.key(key(k, false)); // l i a l
    }
    t.key(key(36, false));
    t.drain();
    assert_eq!(t.visible_name("m2"), "lial");
    // `=` on a's line renames a's workspace.
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.ok("overview");
    let a = t.r.by_handle[&h[0]];
    assert_eq!(
        t.r.overview_items[t.r.overview_sel],
        OverviewItem::Window(a)
    );
    t.key(key(24, false)); // =
    t.drain();
    assert_eq!(
        t.r.prompt.as_ref().map(|p| p.command.clone()),
        Some(vec!["rename-workspace".to_string(), "1".to_string()])
    );
    for k in [46, 0, 34, 37] {
        t.key(key(k, false)); // m a i l
    }
    t.key(key(36, false));
    t.drain();
    assert_eq!(t.visible_name("m1"), "mail");
    // `-` on a workspace with a window is refused, said in the menu bar;
    // on the empty one it deletes it.
    t.ok("overview");
    t.key(key(27, false)); // - on a's line: mail has a window
    assert!(t.r.model.find("mail").is_some());
    assert!(
        t.r.flash
            .as_ref()
            .is_some_and(|f| f.0.contains("has a window"))
    );
    let lial = t.r.model.find("lial").unwrap();
    let at =
        t.r.overview_items
            .iter()
            .position(|&i| i == OverviewItem::Workspace(lial))
            .unwrap();
    t.r.overview_sel = at;
    t.key(key(27, false));
    assert!(t.r.model.find("lial").is_none(), "deleted");
    assert!(t.r.overview, "the list stays");
    assert_eq!(t.visible_name("m2"), "2", "m2 back on what it showed");
}

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        ..Mods::default()
    }
}

/// Type `text` on the sheet (macOS keycodes; capitals with shift).
fn type_text(t: &mut T, text: &str) {
    for c in text.chars() {
        let code = match c.to_ascii_lowercase() {
            ' ' => 49,
            'a' => 0,
            'd' => 2,
            'e' => 14,
            'f' => 3,
            'k' => 40,
            'l' => 37,
            'p' => 35,
            's' => 1,
            't' => 17,
            'x' => 7,
            'y' => 16,
            _ => panic!("no keycode for {c} in this test"),
        };
        let mods = Mods {
            shift: c.is_ascii_uppercase(),
            ..Mods::default()
        };
        t.key(down(code, mods));
    }
}

fn select(t: &mut T, item: OverviewItem) {
    t.r.overview_sel =
        t.r.overview_items
            .iter()
            .position(|&i| i == item)
            .unwrap_or_else(|| panic!("{item:?} not listed"));
}

#[test]
fn the_overview_names_workspaces_with_ctrl_n_r_d_and_letters_still_pick_windows() {
    // Every plain letter but `q` picks a window wherever the highlight
    // is, so the workspace keys are ctrl+n / ctrl+r / ctrl+d.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 100.0),
            win("com.c", "c", 200.0),
            win("com.d", "d", 300.0),
        ],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    const K_ENTER: u16 = 36;
    // ctrl+n on m2's header: a workspace there, its name asked.
    t.ok("overview");
    let m2 = t.mon_id("m2");
    select(&mut t, OverviewItem::Monitor(m2));
    assert_eq!(t.key(down(K_N, ctrl())), KeyDisposition::Swallow);
    t.drain();
    assert!(!t.r.overview, "the sheet asks instead");
    assert!(t.r.prompt.is_some());
    type_text(&mut t, "x");
    t.key(down(K_ENTER, Mods::default()));
    t.drain();
    assert_eq!(t.visible_name("m2"), "x");
    // ctrl+r on x's line renames it.
    t.ok("overview");
    let x = t.r.model.find("x").unwrap();
    select(&mut t, OverviewItem::Workspace(x));
    assert_eq!(t.key(down(K_R, ctrl())), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(
        t.r.prompt.as_ref().map(|p| p.command.clone()),
        Some(vec!["rename-workspace".to_string(), "x".to_string()])
    );
    type_text(&mut t, "y");
    t.key(down(K_ENTER, Mods::default()));
    t.drain();
    let y = t.r.model.find("y").expect("renamed");
    // A plain `d` on y's line is still the fourth window's letter (m1's
    // windows listed: it is the focused monitor again).
    t.focus(h[0]);
    t.ok("overview");
    if !t.r.overview_open.contains(&t.mon_id("m1")) {
        t.r.overview_open.push(t.mon_id("m1"));
        t.r.overview_rebuild(None);
    }
    select(&mut t, OverviewItem::Workspace(y));
    let fourth =
        t.r.overview_items
            .iter()
            .filter_map(|i| match i {
                OverviewItem::Window(w) => Some(*w),
                _ => None,
            })
            .nth(3)
            .unwrap();
    assert_eq!(t.key(down(2, Mods::default())), KeyDisposition::Swallow);
    assert_eq!(t.r.overview_pick, Some(fourth));
    assert!(t.r.model.find("y").is_some(), "a letter deletes nothing");
    t.drain();
    // ctrl+d: y is m2's only workspace now (its empty `2` went), so it
    // stays; an empty z beside m1's `1` goes, and the list stays.
    t.ok("overview");
    select(&mut t, OverviewItem::Workspace(y));
    assert_eq!(t.key(down(2, ctrl())), KeyDisposition::Swallow);
    assert!(t.r.model.find("y").is_some());
    assert!(
        t.r.flash
            .as_ref()
            .is_some_and(|f| f.0.contains("only workspace"))
    );
    t.key(down(53, Mods::default()));
    t.focus(h[0]);
    t.ok("workspace-new z");
    t.ok("overview");
    let z = t.r.model.find("z").unwrap();
    select(&mut t, OverviewItem::Workspace(z));
    assert_eq!(t.key(down(2, ctrl())), KeyDisposition::Swallow);
    assert!(t.r.model.find("z").is_none(), "deleted: {:?}", t.r.flash);
    assert!(t.r.overview, "the list stays");
    // m1's `1` (windows, and m1's only one) is refused, in the menu bar.
    t.r.flash = None;
    let one = t.r.model.find("1").unwrap();
    select(&mut t, OverviewItem::Workspace(one));
    t.key(down(2, ctrl()));
    assert!(t.r.model.find("1").is_some());
    assert!(t.r.flash.is_some());
    // Searching, a plain letter is text and ctrl+r still renames the
    // workspace the search found.
    t.key(down(44, Mods::default())); // /
    t.key(down(16, Mods::default())); // y
    assert_eq!(t.r.overview_query.as_deref(), Some("y"));
    select(&mut t, OverviewItem::Workspace(y));
    t.key(down(K_R, ctrl()));
    t.drain();
    assert_eq!(
        t.r.prompt.as_ref().map(|p| p.command.clone()),
        Some(vec!["rename-workspace".to_string(), "y".to_string()]),
        "ctrl+r renames while searching too"
    );
}

#[test]
fn a_monitor_takes_a_name_from_the_list_or_the_cli_and_keeps_it() {
    let (mut t, _) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    let req = |t: &mut T, args: &[&str]| {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let (resp, o) = t.r.handle_request(&args, t.now);
        t.out.extend(o);
        t.settle();
        resp
    };
    // From the list: ctrl+r on m2's header asks, spaces allowed.
    t.ok("overview");
    let m2 = t.mon_id("m2");
    select(&mut t, OverviewItem::Monitor(m2));
    assert_eq!(t.key(down(K_R, ctrl())), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(
        t.r.prompt.as_ref().map(|p| p.command.clone()),
        Some(vec!["rename-monitor".to_string(), "m2".to_string()])
    );
    type_text(&mut t, "Desk left");
    t.key(down(36, Mods::default()));
    t.drain();
    assert_eq!(t.r.mon_label(m2), "Desk left");
    let names = t
        .out
        .iter()
        .rev()
        .find_map(|o| match o {
            Outcome::MonitorNames(n) => Some(n.clone()),
            _ => None,
        })
        .expect("the daemon is told to save them");
    assert_eq!(names.get("m2").map(String::as_str), Some("Desk left"));
    t.ok("overview");
    let d: Vec<String> =
        t.r.overview_content()
            .rows
            .iter()
            .map(|r| r.desc.clone())
            .collect();
    assert!(d.iter().any(|x| x.contains("2  Desk left")), "{d:?}");
    // `=` on a monitor's line asks too (the 1.11.0 key).
    let m1 = t.mon_id("m1");
    select(&mut t, OverviewItem::Monitor(m1));
    t.key(down(24, Mods::default()));
    t.drain();
    assert!(
        t.r.prompt
            .as_ref()
            .is_some_and(|p| p.command[0] == "rename-monitor")
    );
    // A name another monitor has is said on the sheet, which stays.
    type_text(&mut t, "desk left");
    t.key(down(36, Mods::default()));
    assert!(
        t.r.prompt
            .as_ref()
            .is_some_and(|p| p.hint.contains("another monitor is called"))
    );
    t.key(down(53, Mods::default())); // Esc
    t.drain();
    // From the CLI: by number, by given name (any case), and back.
    assert!(!req(&mut t, &["rename-monitor", "1", "Display m2"]).ok);
    assert!(req(&mut t, &["rename-monitor", "1", "Laptop"]).ok);
    assert_eq!(t.r.mon_label(m1), "Laptop");
    let rows = t.run("list-workspaces --json").data.expect("json");
    let row = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["monitor"] == "m1")
        .unwrap()
        .clone();
    assert_eq!(row["monitor_name"], "Display m1", "the own name stays");
    assert_eq!(row["monitor_given_name"], "Laptop");
    let mons = t.run("list-monitors --json").data.expect("json");
    assert_eq!(mons[0]["name"], "Display m1");
    assert_eq!(mons[0]["given_name"], "Laptop");
    assert!(req(&mut t, &["rename-monitor", "laptop", "Lap"]).ok);
    assert_eq!(t.r.mon_label(m1), "Lap");
    // An empty name gives the monitor its own back.
    assert!(req(&mut t, &["rename-monitor", "Lap", ""]).ok);
    assert_eq!(t.r.mon_label(m1), "Display m1");
    let mons = t.run("list-monitors --json").data.expect("json");
    assert!(mons[0]["given_name"].is_null());
    // Too long, or not letters: refused.
    assert!(!req(&mut t, &["rename-monitor", "1", &"x".repeat(33)]).ok);
    assert!(!req(&mut t, &["rename-monitor", "1", "a/b"]).ok);
    // Unplugged and plugged back: the name waits for it.
    t.replug(vec![mon("m1", 0.0)]);
    assert!(t.r.monitor_names.contains_key("m2"));
    t.replug(vec![mon("m1", 0.0), mon("m2", W)]);
    let m2 = t.mon_id("m2");
    assert_eq!(t.r.mon_label(m2), "Desk left");
    // A restart: the daemon hands the saved names to the new reactor.
    let (mut t2, _) = setup(vec![mon("m1", 0.0), mon("m2", W)], &[]);
    t2.r.set_monitor_names(names);
    let m2 = t2.mon_id("m2");
    assert_eq!(t2.r.mon_label(m2), "Desk left");
}

#[test]
fn two_monitors_of_one_model_are_named_apart() {
    // Same uuid from the system: `distinct_screens` makes the second
    // `dup#2`, left to right, so each keeps its own name.
    let (mut t, _) = setup(vec![mon("dup", 0.0), mon("dup", W)], &[]);
    let req = |t: &mut T, args: &[&str]| {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        t.r.handle_request(&args, t.now).0
    };
    let both = req(&mut t, &["rename-monitor", "Display dup", "X"]);
    assert!(
        !both.ok && both.error.contains("2 monitors"),
        "{}",
        both.error
    );
    assert!(req(&mut t, &["rename-monitor", "1", "Left"]).ok);
    assert!(req(&mut t, &["rename-monitor", "2", "Right"]).ok);
    let (a, b) = (t.mon_id("dup"), t.mon_id("dup#2"));
    assert_eq!((t.r.mon_label(a), t.r.mon_label(b)), ("Left", "Right"));
}

// ---- alt+shift+m: move to a workspace by name, made when new -----------------

/// A plain key down, by macOS keycode.
fn press(code: u16) -> RawKeyEvent {
    down(code, Mods::default())
}

/// Type `text` (lowercase letters, digits 1-3, `-`) on the sheet.
fn type_on(t: &mut T, text: &str) {
    for c in text.chars() {
        let code = match c {
            'a' => 0x00,
            's' => 0x01,
            'd' => 0x02,
            'h' => 0x04,
            'g' => 0x05,
            'c' => 0x08,
            'b' => 0x0B,
            'w' => 0x0D,
            'e' => 0x0E,
            'r' => 0x0F,
            't' => 0x11,
            '1' => 0x12,
            '2' => 0x13,
            '3' => 0x14,
            '-' => 0x1B,
            'o' => 0x1F,
            'i' => 0x22,
            'p' => 0x23,
            'l' => 0x25,
            'n' => 0x2D,
            'm' => 0x2E,
            'x' => 0x07,
            'z' => 0x06,
            _ => panic!("no keycode for {c}"),
        };
        t.key(press(code));
    }
}

const ENTER: u16 = 0x24;
const ESC: u16 = 0x35;

#[test]
fn alt_shift_m_moves_the_window_to_a_new_workspace_and_goes_along() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.chrome", "page", 400.0)],
    );
    t.focus(h[1]);
    // The chord, as pressed: alt+shift+m opens the list for that window.
    let chord = RawKeyEvent::Down {
        keycode: 0x2E,
        mods: Mods {
            alt: true,
            shift: true,
            ..Mods::default()
        },
        repeat: false,
    };
    assert_eq!(t.key(chord), KeyDisposition::Swallow);
    t.drain();
    let page = t.r.by_handle[&h[1]];
    assert_eq!(t.r.overview_moving, Some(page));
    assert_eq!(t.r.overview_move_asked, Some(true));
    // The chord still held repeats: that is not text.
    t.key(chord);
    assert_eq!(t.r.overview_query.as_deref(), Some(""));
    let title = t.r.overview_content().title;
    assert!(title.starts_with("move chrome to workspace: "), "{title}");
    // The workspaces are offered; a new name heads the list.
    type_on(&mut t, "web");
    let (rows, items) = t.r.overview_rows();
    assert_eq!(items[0], OverviewItem::NewWorkspace, "{rows:?}");
    assert!(rows[0].desc.contains("new workspace web on"), "{rows:?}");
    assert_eq!(t.key(press(ENTER)), KeyDisposition::Swallow);
    t.drain();
    t.settle();
    let web = t.r.model.find("web").expect("made by the move");
    assert!(t.r.model.is_kept(web), "kept, as workspace-new makes one");
    assert_eq!(t.r.ws_monitor(web), t.mon_id("m1"));
    assert_eq!(t.ws_of(h[1]), web);
    assert_eq!(t.visible_name("m1"), "web", "we went along");
    assert_eq!(t.focused(), Some(h[1]));
    assert_eq!(
        t.frame(h[1]),
        r(0.0, 0.0, W, H),
        "alone, it fills the screen"
    );
    assert!(!t.r.overview, "the sheet is gone");
    assert_eq!(t.r.overview_moving, None);
    // An existing name: there, and along again; web stays (kept).
    t.ok("move-node-to-workspace --create --focus-follows-window");
    type_on(&mut t, "1");
    assert_eq!(t.r.overview_items[t.r.overview_sel], {
        let one = t.r.model.find("1").unwrap();
        OverviewItem::Workspace(one)
    });
    t.key(press(ENTER));
    t.drain();
    t.settle();
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.r.model.name_of(t.ws_of(h[1])), Some("1"));
    assert_eq!(t.focused(), Some(h[1]));
    assert_eq!(
        t.r.model.find("web"),
        Some(web),
        "an emptied kept one stays"
    );
}

#[test]
fn alt_shift_m_esc_cancels_and_a_bad_name_says_why() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    t.focus(h[1]);
    let ws = t.ws_of(h[1]);
    t.ok("move-node-to-workspace --create --focus-follows-window");
    type_on(&mut t, "zz");
    assert_eq!(t.key(press(ESC)), KeyDisposition::Swallow);
    t.drain();
    assert!(!t.r.overview, "Esc puts the question away");
    assert!(t.r.model.find("zz").is_none(), "nothing made");
    assert_eq!(t.ws_of(h[1]), ws, "nothing moved");
    assert_eq!(t.focused(), Some(h[1]));
    // `next` is a word of `workspace`: the list says so and Enter does
    // nothing but say it again; the question stays for another try.
    t.ok("move-node-to-workspace --create --focus-follows-window");
    type_on(&mut t, "next");
    let (rows, items) = t.r.overview_rows();
    assert!(items.is_empty(), "{rows:?}");
    assert!(rows[0].desc.contains("pick another name"), "{rows:?}");
    t.key(press(ENTER));
    t.drain();
    assert!(t.r.overview, "still asking");
    assert!(t.r.model.find("next").is_none());
    assert!(t.r.flash.as_ref().is_some_and(|f| f.0.contains("next")));
    assert_eq!(t.ws_of(h[1]), ws);
}

#[test]
fn move_node_to_workspace_create_with_a_name_from_the_cli() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 400.0),
            win("com.c", "c", W + 100.0),
        ],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[1]);
    let resp = t.run("move-node-to-workspace --create notes");
    assert!(resp.ok, "{}", resp.error);
    assert!(resp.stdout.contains("notes made"), "{}", resp.stdout);
    let notes = t.r.model.find("notes").unwrap();
    assert!(t.r.model.is_kept(notes));
    assert_eq!(
        t.r.ws_monitor(notes),
        t.mon_id("m1"),
        "the window's monitor"
    );
    assert_eq!(t.ws_of(h[1]), notes);
    assert_eq!(t.visible_name("m1"), "1", "no flag: we stay");
    // Without --create the AeroSpace command is as it was: a name it
    // does not know is made on the way, not kept.
    t.focus(h[0]);
    t.ok("move-node-to-workspace scratch");
    let s = t.r.model.find("scratch").unwrap();
    assert!(!t.r.model.is_kept(s));
    // The question is asked where you are, not on the overview's monitor.
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.focus(h[2]);
    t.calls();
    t.ok("move-node-to-workspace --create");
    t.drain();
    let on: Vec<String> = t
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::OverlayOn(u) => Some(u),
            _ => None,
        })
        .collect();
    assert_eq!(on.last().map(String::as_str), Some("m2"), "{on:?}");
}

// ---- one window each ----------------------------------------------------------

/// A laptop alone, `one_window_each = "laptop"`, `a` open at start.
fn lone_laptop() -> (T, Vec<WindowHandle>) {
    let (f, h) = fake_with(vec![laptop("lap", 0.0)], &[win("com.a", "a", 0.0)]);
    (start(f, cfg_laptop(), None), h)
}

/// Open a window of an app called `name` (bundle `bundle`).
fn open_app(t: &mut T, bundle: &str, name: &str, title: &str) -> WindowHandle {
    let pid =
        t.r.apps
            .iter()
            .find_map(|(&pid, a)| (a.info.bundle_id.as_deref() == Some(bundle)).then_some(pid));
    let pid = match pid {
        Some(p) => p,
        None => t.fake().add_app(bundle, name),
    };
    let h = t
        .fake()
        .add_window(pid, title, r(100.0, 100.0, 300.0, 300.0));
    t.settle();
    h
}

fn ws_name_of(t: &T, h: WindowHandle) -> String {
    t.r.model.name_of(t.ws_of(h)).unwrap().to_string()
}

#[test]
fn on_a_lone_laptop_each_new_window_gets_a_workspace_named_after_its_app() {
    let (mut t, h) = lone_laptop();
    assert!(t.r.one_each_on);
    t.focus(h[0]);
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    assert_eq!(ws_name_of(&t, page), "chrome");
    assert_eq!(t.visible_name("lap"), "chrome", "we are taken there");
    assert_eq!(t.focused(), Some(page));
    assert_eq!(
        t.frame(page),
        r(0.0, 0.0, W, H),
        "alone, it fills the screen"
    );
    assert!(
        !t.r.model.is_kept(t.ws_of(page)),
        "goes with its last window"
    );
    assert!(
        is_parked(&t.frame(h[0]), &[r(0.0, 0.0, W, H)]),
        "a is hidden"
    );
    // The same app again, and a name taken: -2, -3.
    let docs = open_app(&mut t, "com.google.Chrome", "Google Chrome", "docs");
    assert_eq!(ws_name_of(&t, docs), "chrome-2");
    t.ok("workspace-new code");
    let src = open_app(
        &mut t,
        "com.microsoft.VSCode",
        "Visual Studio Code",
        "main.rs",
    );
    assert_eq!(
        ws_name_of(&t, src),
        "code-2",
        "code is taken (made by hand)"
    );
    assert_eq!(t.visible_name("lap"), "code-2");
}

#[test]
fn one_window_each_leaves_dialogs_floats_and_rule_windows_where_they_belong() {
    let (f, h) = fake_with(vec![laptop("lap", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut c = cfg_laptop();
    c.rules = vec![
        Rule {
            app_id: Some("com.calc".into()),
            float: true,
            ..Rule::default()
        },
        Rule {
            app_id: Some("com.slack".into()),
            workspace: Some("chat".into()),
            ..Rule::default()
        },
    ];
    let mut t = start(f, c, None);
    t.focus(h[0]);
    let one = t.ws_of(h[0]);
    let n = t.r.model.workspaces_on(t.mon_id("lap")).len();
    // A dialog of a's.
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let modal = Shape {
        modal: true,
        ..Shape::document()
    };
    let d = t
        .fake()
        .add_window_with(pid, "Save?", r(350.0, 350.0, 300.0, 150.0), modal);
    t.settle();
    assert_eq!(t.r.wins[t.r.by_handle[&d]].w.kind, WindowKind::Floating);
    assert_eq!(t.ws_of(d), one, "the dialog stays with its window");
    // A window a rule floats.
    let calc = open_app(&mut t, "com.calc", "Calculator", "calc");
    assert_eq!(t.ws_of(calc), one);
    assert_eq!(
        t.r.model.workspaces_on(t.mon_id("lap")).len(),
        n,
        "none made"
    );
    assert_eq!(t.visible_name("lap"), "1");
    // A rule's workspace wins, quietly, as without one window each.
    t.focus(h[0]);
    let slack = open_app(&mut t, "com.slack", "Slack", "general");
    assert_eq!(ws_name_of(&t, slack), "chat");
    assert_eq!(t.visible_name("lap"), "1");
    assert_eq!(t.focused(), Some(h[0]));
}

#[test]
fn one_window_each_last_window_closing_goes_back_to_the_one_before() {
    let (mut t, h) = lone_laptop();
    t.focus(h[0]);
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    let docs = open_app(&mut t, "com.google.Chrome", "Google Chrome", "docs");
    assert_eq!(t.visible_name("lap"), "chrome-2");
    t.fake().remove_window(docs);
    t.settle();
    assert_eq!(t.visible_name("lap"), "chrome", "the one shown before");
    assert!(t.r.model.find("chrome-2").is_none(), "gone with its window");
    assert_eq!(t.focused(), Some(page));
    assert_eq!(t.frame(page), r(0.0, 0.0, W, H));
    // Its "before" is gone too: the first other one with windows.
    t.fake().remove_window(page);
    t.settle();
    assert_eq!(t.visible_name("lap"), "1");
    assert!(t.r.model.find("chrome").is_none());
    assert_eq!(t.focused(), Some(h[0]));
    // A workspace made or named by hand stays, emptied and shown.
    t.ok("move-node-to-workspace --create --focus-follows-window keep");
    let k = t.r.model.find("keep").unwrap();
    assert_eq!(t.visible_name("lap"), "keep");
    t.fake().remove_window(h[0]);
    t.settle();
    assert_eq!(t.visible_name("lap"), "keep");
    assert_eq!(t.r.model.find("keep"), Some(k));
}

#[test]
fn one_window_each_is_off_with_a_monitor_that_is_not_the_laptop() {
    for mons in [
        vec![mon("ext", 0.0)],
        vec![laptop("lap", 0.0), mon("ext", W)],
    ] {
        let (f, h) = fake_with(mons, &[win("com.a", "a", 0.0)]);
        let mut t = start(f, cfg_laptop(), None);
        assert!(!t.r.one_each_on);
        t.focus(h[0]);
        let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
        assert_eq!(t.ws_of(page), t.ws_of(h[0]), "it tiles beside a");
        assert!(t.r.model.find("chrome").is_none());
    }
    // `always`: on any monitor.
    let (f, h) = fake_with(vec![mon("ext", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut c = cfg_laptop();
    c.workspaces.one_window_each = tatami_config::OneWindowEach::Always;
    let mut t = start(f, c, None);
    t.focus(h[0]);
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    assert_eq!(ws_name_of(&t, page), "chrome");
}

#[test]
fn one_window_each_never_is_todays_behaviour_on_a_lone_laptop() {
    let (f, h) = fake_with(
        vec![laptop("lap", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let mut t = start(f, cfg(), None);
    assert!(!t.r.one_each_on);
    assert_eq!(t.ws_of(h[0]), t.ws_of(h[1]), "no spread at start");
    t.focus(h[0]);
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    assert_eq!(t.ws_of(page), t.ws_of(h[0]));
    t.fake().remove_window(h[1]);
    t.fake().remove_window(page);
    t.settle();
    assert_eq!(t.visible_name("lap"), "1");
}

#[test]
fn spread_workspaces_splits_what_tatami_made_and_leaves_yours_whole() {
    let (mut t, h) = lone_laptop();
    t.focus(h[0]);
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    let docs = open_app(&mut t, "com.google.Chrome", "Google Chrome", "docs");
    // Side by side on purpose: docs into chrome (made by one window each).
    t.focus(docs);
    t.ok("move-node-to-workspace --create --focus-follows-window chrome");
    let chrome = t.r.model.find("chrome").unwrap();
    assert_eq!(t.tiles_in(chrome), [page, docs]);
    // And a pair in a workspace of your own.
    t.ok("workspace-new mine");
    let mine = t.r.model.find("mine").unwrap();
    let x = open_app(&mut t, "com.x", "X", "x1");
    let y = open_app(&mut t, "com.y", "Y", "y1");
    for w in [x, y] {
        t.focus(w);
        t.ok("move-node-to-workspace mine");
    }
    assert_eq!(t.tiles_in(mine), [x, y]);
    // New windows and closes leave both pairs alone.
    let z = open_app(&mut t, "com.z", "Z", "z1");
    t.fake().remove_window(z);
    t.settle();
    assert_eq!(t.tiles_in(chrome), [page, docs]);
    // The command spreads the focused monitor; the focused window stays.
    t.ok("workspace chrome");
    t.focus(docs);
    let resp = t.run("spread-workspaces");
    assert!(
        resp.ok && resp.stdout.contains("1 window"),
        "{}",
        resp.stdout
    );
    assert_eq!(t.tiles_in(chrome), [docs]);
    assert_eq!(ws_name_of(&t, page), "chrome-2");
    assert_eq!(t.focused(), Some(docs));
    assert_eq!(t.visible_name("lap"), "chrome");
    assert_eq!(t.tiles_in(mine), [x, y], "yours stay whole");
    let resp = t.run("spread-workspaces");
    assert!(resp.stdout.contains("nothing to spread"), "{}", resp.stdout);
}

#[test]
fn unplugging_the_last_other_monitor_spreads_the_laptop() {
    // With `[desks] fewer_monitors = "keep"` too: turning one window each
    // on spreads, whatever a fold does otherwise.
    for fewer in [
        tatami_config::FewerMonitors::Spread,
        tatami_config::FewerMonitors::Keep,
    ] {
        unplug_spreads(fewer);
    }
}

fn unplug_spreads(fewer: tatami_config::FewerMonitors) {
    let lap = laptop("lap", 0.0);
    let dell = mon("dell", W);
    let (f, h) = fake_with(
        vec![lap.clone(), dell.clone()],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 400.0),
            win("com.c", "c", W + 100.0),
            win("com.d", "d", W + 400.0),
        ],
    );
    let mut c = cfg_laptop();
    c.desks.fewer_monitors = fewer;
    let mut t = start(f, c, None);
    assert!(!t.r.one_each_on);
    // Your own workspace on the Dell, two windows in it.
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.ok("rename-workspace work");
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    assert_eq!(t.ws_of(h[0]), t.ws_of(h[1]));
    t.replug(vec![lap.clone()]);
    assert!(t.r.one_each_on);
    let one = t.ws_of(h[0]);
    assert_eq!(t.tiles_in(one), [h[0]], "the focused window stays");
    assert_eq!(ws_name_of(&t, h[1]), "b");
    let work = t.r.model.find("work").unwrap();
    assert_eq!(t.tiles_in(work), [h[2], h[3]], "yours stay whole");
    assert_eq!(t.focused(), Some(h[0]));
    // Plugging the Dell back merges nothing.
    t.replug(vec![lap, dell]);
    assert!(!t.r.one_each_on);
    assert_eq!(ws_name_of(&t, h[1]), "b");
    assert_eq!(t.tiles_in(one), [h[0]]);
}

#[test]
fn one_window_each_spreads_at_the_first_start_and_not_again() {
    // A layout from 1.12 (no `one_window_each` in it): a and b share 1,
    // c and d share `mine` (named by hand).
    let wins = || {
        vec![
            win("com.a", "a", 0.0),
            win("com.b", "b", 300.0),
            win("com.c", "c", 500.0),
            win("com.d", "d", 700.0),
        ]
    };
    let (f, h) = fake_with(vec![laptop("lap", 0.0)], &wins());
    let mut t = start(f, cfg(), None);
    t.ok("workspace-new mine");
    for &w in &h[2..] {
        t.focus(w);
        t.ok("move-node-to-workspace mine");
    }
    t.ok("workspace 1");
    t.focus(h[0]);
    let old = t.r.snapshot();
    assert!(!old.one_window_each);
    let json = serde_json::to_string(&old).unwrap();
    assert!(
        !json.contains("one_window_each"),
        "written as 1.12 wrote it"
    );
    let saved: SavedState = serde_json::from_str(&json).unwrap();
    // 1.13 starts (or takes the hot swap) on the lone laptop.
    let (f, h) = fake_with(vec![laptop("lap", 0.0)], &wins());
    let mut t = start(f, cfg_laptop(), Some(saved));
    t.settle();
    let names: Vec<String> = h.iter().map(|&w| ws_name_of(&t, w)).collect();
    assert_eq!(
        names,
        ["1", "b", "mine", "mine"],
        "a stays, b goes, mine whole"
    );
    let now = t.r.snapshot();
    assert!(now.one_window_each);
    assert!(
        serde_json::to_string(&now)
            .unwrap()
            .contains("\"one_window_each\":true")
    );
    // Put b back beside a on purpose; the next start keeps them so.
    t.focus(h[1]);
    t.ok("move-node-to-workspace --create 1");
    let again = t.r.snapshot();
    let (f, h) = fake_with(vec![laptop("lap", 0.0)], &wins());
    let t = start(f, cfg_laptop(), Some(again));
    let names: Vec<String> = h.iter().map(|&w| ws_name_of(&t, w)).collect();
    assert_eq!(names, ["1", "1", "mine", "mine"]);
}

#[test]
fn workspace_names_from_app_names() {
    use super::app_ws_base as base;
    assert_eq!(base("Google Chrome"), "chrome");
    assert_eq!(base("Visual Studio Code"), "code");
    assert_eq!(base("Microsoft Teams (work or school)"), "teams");
    assert_eq!(base("Adobe Photoshop 2024"), "photoshop");
    assert_eq!(base("zoom.us"), "zoom-us");
    assert_eq!(base("Plyterm"), "plyterm");
    assert_eq!(base("Ünïcode Äpp"), "äpp");
    assert_eq!(base("next"), "next-app");
    assert_eq!(base(""), "window");
    assert_eq!(base("--"), "window");
    let long = base("Averyveryveryverylongapplicationname");
    assert_eq!(long.chars().count(), 24);
    for n in [long.clone(), format!("{long}-99")] {
        assert!(tatami_protocol::check_workspace_name(&n).is_ok(), "{n}");
    }
}

#[test]
fn the_overview_with_five_single_window_workspaces() {
    let (mut t, h) = lone_laptop();
    t.focus(h[0]);
    for (bundle, name, title) in [
        ("com.google.Chrome", "Google Chrome", "Pull requests"),
        (
            "com.microsoft.VSCode",
            "Visual Studio Code",
            "main.rs — tatami",
        ),
        ("com.vgupta.plyterm", "Plyterm", "~/src"),
        ("com.apple.mail", "Mail", "Inbox"),
    ] {
        open_app(&mut t, bundle, name, title);
    }
    t.ok("overview");
    let (rows, _) = t.r.overview_rows();
    let text: Vec<String> = rows
        .iter()
        .map(|r| format!("{:>2} {}", r.key, r.desc))
        .collect();
    println!("{}", text.join("\n"));
    // A header, then per workspace its line and its window's.
    assert_eq!(rows.len(), 1 + 5 * 2, "{text:#?}");
}

// ---- no window left overlapping: lock, unlock and dock with or without
// their notifications (1.14.0 at work: none came) ---------------------------

/// Every tile of a shown workspace in its slot (not held for its app's
/// full screen), every tile of a hidden one parked.
fn assert_in_slots(t: &mut T) {
    let mons: Vec<Rect> = t.r.monitors.values().map(|m| m.info.frame).collect();
    let tiles: Vec<(WindowHandle, bool, Option<Rect>, bool)> =
        t.r.wins
            .values()
            .filter(|m| m.leaf.is_some() && !m.w.away())
            .map(|m| (m.w.handle, t.r.model.is_visible(m.ws), m.slot, m.app_full))
            .collect();
    for (h, shown, slot, full) in tiles {
        let at = t.frame(h);
        if shown {
            assert!(!full, "{h:?} held for its app's full screen at {at:?}");
            assert_eq!(Some(at), slot, "{h:?} out of its slot");
        } else {
            assert!(is_parked(&at, &mons), "{h:?} hidden but at {at:?}");
        }
    }
}

#[test]
fn a_lock_seen_only_by_the_poll_holds_and_puts_back_what_was_shown() {
    // No lock notification at all: the system's word, asked on the app
    // scan, is enough.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.google.Chrome", "page", 0.0),
            win("com.microsoft.teams2", "chat", 400.0),
            win("com.bruno", "api", W),
        ],
    );
    let mut t = start(f, cfg(), None);
    t.focus(h[1]);
    t.ok("move-node-to-workspace --create teams");
    t.fake().raise(h[0]).unwrap();
    t.pump();
    t.settle();
    t.fake().set_screen_locked(Some(false));
    t.elapse(super::APP_SCAN_EVERY);
    let log = log_of(|| {
        t.fake().set_screen_locked(Some(true));
        t.elapse(super::APP_SCAN_EVERY);
        assert!(t.r.away.locked, "taken as locked");
        assert!(t.r.session_held());
        t.replug(Vec::new());
        t.fake().raise(h[1]).unwrap();
        t.pump();
        t.settle();
        assert_eq!(t.visible_name("m1"), "1", "no switch while locked");
        t.replug(vec![mon("m1", 0.0), mon("m2", W)]);
        t.fake().set_screen_locked(Some(false));
        t.elapse(super::APP_SCAN_EVERY);
        assert!(!t.r.away.any(), "taken as unlocked");
        t.focus(h[1]);
        assert_eq!(t.visible_name("m1"), "1", "no switch while settling");
        t.elapse(super::SESSION_SETTLE);
        t.settle();
        t.elapse(super::REASSERT_AFTER);
        t.settle();
    });
    assert!(!t.r.session_held());
    assert_eq!(t.visible_name("m1"), "1");
    assert_eq!(t.focused(), Some(h[0]), "Chrome has the focus back");
    assert_in_slots(&mut t);
    for line in [
        "session: the system says locked though no lock was reported",
        "session: the system says unlocked though no unlock was reported",
        "session: put back what was shown before",
        "layout: laid out again with every give-up forgotten (the session is back)",
        "layout: laid out again with every give-up forgotten (once more",
    ] {
        assert!(log.contains(line), "{line:?} not in:\n{log}");
    }
}

#[test]
fn an_unlock_seen_only_by_the_poll_is_taken_at_the_next_scan() {
    use crate::platform::SessionEvent as S;
    let (mut t, _) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    t.fake().set_screen_locked(Some(true));
    session(&mut t, S::Locked);
    t.elapse(super::APP_SCAN_EVERY);
    assert!(t.r.away.locked);
    // Unlocked a moment later, and its notification never comes: not
    // held until `LOCK_CHECK_AFTER`, taken at the next scan.
    t.fake().set_screen_locked(Some(false));
    t.elapse(super::APP_SCAN_EVERY);
    assert!(!t.r.away.any(), "taken as unlocked at once");
    // The notification late, after the poll: nothing more.
    session(&mut t, S::Unlocked);
    t.elapse(super::SESSION_SETTLE);
    t.settle();
    assert!(!t.r.session_held());
    // A flag that lags the notifications either way is not a lock.
    session(&mut t, S::Locked);
    session(&mut t, S::Unlocked);
    t.elapse(super::APP_SCAN_EVERY);
    assert!(!t.r.away.any(), "the flag still says unlocked: no change");
    t.fake().set_screen_locked(Some(true));
    t.elapse(super::APP_SCAN_EVERY);
    assert!(t.r.away.locked, "the system says locked: it is");
    t.fake().set_screen_locked(None);
    t.elapse(super::APP_SCAN_EVERY);
    assert!(t.r.away.locked, "a system that cannot say changes nothing");
}

#[test]
fn the_screen_saver_and_a_switch_of_user_hold_like_a_lock() {
    use crate::platform::SessionEvent as S;
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let mut t = start(f, cfg(), None);
    t.focus(h[1]);
    t.ok("move-node-to-workspace --create b");
    t.focus(h[0]);
    for (go, back) in [
        (S::SaverStarted, S::SaverStopped),
        (S::SwitchedOut, S::SwitchedIn),
    ] {
        session(&mut t, go);
        assert!(t.r.session_held(), "{go:?}");
        t.fake().raise(h[1]).unwrap();
        t.pump();
        t.settle();
        assert_eq!(t.visible_name("m1"), "1", "no switch while away");
        session(&mut t, back);
        assert!(!t.r.away.any());
        t.elapse(super::SESSION_SETTLE);
        t.settle();
        assert!(!t.r.session_held());
        assert_eq!(t.visible_name("m1"), "1");
        assert_in_slots(&mut t);
    }
}

#[test]
fn a_window_moved_over_another_monitor_is_not_taken_for_its_app_s_full_screen() {
    // At a dock macOS moves windows about; one it left on the whole of
    // another monitor was taken for its app's full screen and never
    // written again, over the tiles beneath it.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 400.0),
            win("com.c", "c", W),
            win("com.d", "d", W + 400.0),
        ],
    );
    t.calls();
    // c's workspace is on m2; macOS puts it over the whole of m1.
    t.fake().app_set_frame(h[2], r(0.0, 0.0, W, H));
    t.settle();
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert!(!app_full(&t, h[2]));
    assert_in_slots(&mut t);
}

#[test]
fn focus_and_screen_churn_with_no_session_event_ends_with_every_window_in_its_slot() {
    // The report from work: no session event reached the reactor, focus
    // events switched workspaces in, a window was taken for its app's
    // full screen, and windows were left overlapping until a profile was
    // loaded by hand.
    let (f, h) = fake_with(
        vec![laptop("lap", 0.0), mon("ext", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", 400.0),
            win("com.c", "c", W),
            win("com.d", "d", W + 400.0),
        ],
    );
    let mut c = cfg();
    c.desks.fewer_monitors = tatami_config::FewerMonitors::Keep;
    let mut t = start(f, c, None);
    t.focus(h[3]);
    t.ok("move-node-to-workspace --create mail");
    t.focus(h[0]);
    // Undocked and docked again, with macOS moving windows about and
    // apps raising their own on the way.
    t.fake().set_screens(vec![laptop("lap", 0.0)]);
    t.pump();
    t.fake().app_set_frame(h[2], r(0.0, 0.0, W, H));
    t.pump();
    t.elapse(super::SCREENS_SETTLE);
    t.settle();
    t.focus(h[3]);
    t.fake()
        .set_screens(vec![laptop("lap", 0.0), mon("ext", W)]);
    t.pump();
    t.elapse(super::SCREENS_SETTLE);
    t.settle();
    // While the change is still being asserted, macOS puts a over the
    // whole laptop and b over the whole of the other monitor.
    t.focus(h[0]);
    t.fake().app_set_frame(h[0], r(0.0, 0.0, W, H));
    t.settle();
    assert!(
        app_full(&t, h[0]),
        "taken for now, while the change is asserted"
    );
    t.fake().app_set_frame(h[1], r(W, 0.0, W, H));
    t.settle();
    t.elapse(super::REASSERT_AFTER);
    t.settle();
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_in_slots(&mut t);
    assert!(
        t.r.wins.values().all(|m| !m.app_full),
        "nothing held for an app's full screen"
    );
}

#[test]
fn an_app_s_own_full_screen_taken_up_in_calm_survives_a_lock() {
    use crate::platform::SessionEvent as S;
    let (mut t, h) = ply_and_b();
    enter_app_full_screen(&mut t, h[0]);
    assert!(app_full(&t, h[0]));
    t.calls();
    session(&mut t, S::Locked);
    session(&mut t, S::Unlocked);
    t.elapse(super::SESSION_SETTLE);
    t.settle();
    t.elapse(super::REASSERT_AFTER);
    t.settle();
    assert!(app_full(&t, h[0]), "still Ply's own full screen");
    assert_eq!(set_frames(&t.calls(), h[0]), vec![], "never written");
    assert_eq!(t.frame(h[0]), FULL);
}

#[test]
fn a_full_screen_hold_taken_up_while_settling_is_asked_again() {
    // Taken up while macOS moved windows about, the hold is not believed:
    // the window is laid out in its slot, and held again only if its app
    // puts it back over the monitor.
    use crate::platform::SessionEvent as S;
    let (mut t, h) = ply_and_b();
    session(&mut t, S::Locked);
    session(&mut t, S::Unlocked);
    t.fake().app_set_frame(h[0], FULL);
    t.settle();
    assert!(app_full(&t, h[0]), "held for now");
    t.elapse(super::SESSION_SETTLE);
    t.settle();
    assert!(!app_full(&t, h[0]), "not believed");
    assert_in_slots(&mut t);
    // Its app puts it back, in calm: held again.
    t.elapse(super::REASSERT_AFTER);
    t.settle();
    enter_app_full_screen(&mut t, h[0]);
    assert!(app_full(&t, h[0]));
}

#[test]
fn a_window_that_will_not_hide_is_said_once_then_minimised_and_shown_with_its_workspace() {
    // At the dock Bruno would not hide: "window will not hide" every
    // three seconds, in front of the workspace shown, for good.
    let (mut t, h) = two_and_one();
    let ws5 = t.ws_of(h[2]);
    t.fake().set_behaviour(
        h[2],
        Behaviour {
            ignore_frames: true,
            ..Default::default()
        },
    );
    t.calls();
    let log = log_of(|| {
        t.ok("workspace 1");
        for _ in 0..super::HIDE_TRIES + 1 {
            t.elapse(super::APP_SCAN_EVERY);
            t.settle();
        }
    });
    assert_eq!(
        log.matches("window will not hide").count(),
        1,
        "said once:\n{log}"
    );
    assert!(
        log.contains("minimised it until its workspace is shown"),
        "{log}"
    );
    assert!(t.calls().contains(&FakeCall::SetMinimized(h[2], true)));
    assert!(t.r.wins[t.r.by_handle[&h[2]]].w.minimized);
    assert_eq!(t.ws_of(h[2]), ws5, "still on its own workspace");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, 500.0, H));
    assert_eq!(t.frame(h[1]), r(500.0, 0.0, 500.0, H));
    // No more writes to it while it is minimised.
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(set_frames(&t.calls(), h[2]), vec![]);
    // Its workspace shown: back, a tile there.
    let log = log_of(|| t.ok("workspace 5"));
    assert!(t.calls().contains(&FakeCall::SetMinimized(h[2], false)));
    assert!(!t.r.wins[t.r.by_handle[&h[2]]].w.minimized);
    assert_eq!(t.tiles_in(ws5), [h[2]]);
    assert!(
        log.contains("un-minimised the window that would not hide"),
        "{log}"
    );
}

#[test]
fn a_hide_refused_for_a_while_is_counted_when_it_ends() {
    let (mut t, h) = two_and_one();
    t.fake().set_behaviour(
        h[2],
        Behaviour {
            drop_writes: 3,
            ..Default::default()
        },
    );
    let log = log_of(|| {
        t.ok("workspace 1");
        t.elapse(super::APP_SCAN_EVERY);
        t.settle();
    });
    assert_eq!(log.matches("window will not hide").count(), 1, "{log}");
    assert!(log.contains("window hid after refusing to"), "{log}");
    assert!(log.contains("tries=1"), "{log}");
    assert!(!t.r.wins[t.r.by_handle[&h[2]]].w.minimized);
    assert_in_slots(&mut t);
}

#[test]
fn docking_a_laptop_in_one_window_each_restores_the_saved_desk_window_for_window() {
    // A laptop alone, one window each, docked into a desk saved earlier:
    // every saved window ends on its saved monitor and workspace, a
    // window shown with no create event included (the restore asks every
    // app first), and one whose app is running but whose window comes a
    // little later (its slot waits for it, as a profile's does).
    let mons = || vec![laptop("lap", 0.0), mon("e1", W), mon("e2", 2.0 * W)];
    let (f, h) = fake_with(
        mons(),
        &[
            win("com.a", "a", 0.0),
            win("com.b", "b", W + 100.0),
            win("com.c", "c", W + 500.0),
            win("com.d", "d", 2.0 * W + 100.0),
            win("com.f", "f", 2.0 * W + 500.0),
        ],
    );
    let mut t = start(f, cfg_laptop(), None);
    t.focus(h[2]);
    t.ok("move-node-to-workspace --create mail");
    t.focus(h[0]);
    let saved = t.r.snapshot();
    let want: Vec<(String, String)> = h
        .iter()
        .map(|&w| {
            let ws = t.ws_of(w);
            (
                t.r.mon_uuid(t.r.ws_monitor(ws)),
                t.r.ws_name(ws).to_string(),
            )
        })
        .collect();
    assert_eq!(want[2], ("e1".to_string(), "mail".to_string()));
    t.r.set_desks(vec![saved.desk_info()]);
    t.elapse(super::DESK_FILE_AFTER);
    t.replug(vec![laptop("lap", 0.0)]);
    assert!(t.r.one_each_on);
    // On the laptop: d is closed, and f's app shows its window again
    // without telling anyone.
    let pid_d = t.r.wins[t.r.by_handle[&h[3]]].w.pid;
    let pid_f = t.r.wins[t.r.by_handle[&h[4]]].w.pid;
    t.fake().remove_window(h[3]);
    t.fake().remove_window(h[4]);
    t.settle();
    let f2 = t
        .fake()
        .add_window(pid_f, "f", r(100.0, 100.0, 300.0, 300.0));
    t.fake().take_events();
    // Docked.
    t.out.clear();
    t.replug(mons());
    assert_eq!(t.desk_change_spread(), Some(false));
    let out = t.r.restore_desk(saved, false, t.now);
    t.out.extend(out);
    t.settle();
    assert!(
        t.r.by_handle.contains_key(&f2),
        "the unannounced window is found by the restore itself"
    );
    assert_eq!(t.r.ws_name(t.ws_of(f2)), want[4].1);
    // d's window comes ten seconds later.
    t.elapse(Duration::from_secs(10));
    let d2 = t
        .fake()
        .add_window(pid_d, "d", r(100.0, 100.0, 300.0, 300.0));
    t.settle();
    t.elapse(super::REASSERT_AFTER);
    t.settle();
    let now: Vec<WindowHandle> = vec![h[0], h[1], h[2], d2, f2];
    for (i, &w) in now.iter().enumerate() {
        let ws = t.ws_of(w);
        let got = (
            t.r.mon_uuid(t.r.ws_monitor(ws)),
            t.r.ws_name(ws).to_string(),
        );
        assert_eq!(got, want[i], "window {i}");
    }
    assert!(!t.r.one_each_on);
    assert_eq!(t.visible_name("lap"), want[0].1);
    assert_eq!(t.visible_name("e1"), want[1].1);
    assert_eq!(t.visible_name("e2"), want[3].1);
    assert!(
        !t.calls().iter().any(|c| matches!(c, FakeCall::Launch(_))),
        "a desk launches nothing"
    );
    assert_in_slots(&mut t);
}

// ---- each program in its own workspace (the default from 2.0.0), and
// workspaces left empty go ----------------------------------------------------

/// The shipped defaults (`new_window = "ask"`), with no gaps and plain
/// tiles so frames are easy to name.
fn cfg_default() -> Config {
    let mut c = Config::default();
    c.gaps.inner = 0;
    c.gaps.outer = Outer::all(0);
    c.layout.default = Layout::HTiles;
    c
}

/// `cfg_default` with `new_window = "own-workspace"`: every window a
/// workspace of its own, no chooser.
fn cfg_own_default() -> Config {
    let mut c = cfg_default();
    c.workspaces.new_window = tatami_config::NewWindow::OwnWorkspace;
    c
}

#[test]
fn own_workspace_gives_a_program_a_workspace_of_its_own_and_it_moves_in_as_a_split() {
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg_own_default(), None);
    t.focus(h[0]);
    // Launched: a workspace of its own on the monitor it opened on,
    // shown, focused, the whole screen.
    let b = t.open("com.b", "b", 100.0);
    assert_eq!(ws_name_of(&t, b), "b");
    assert_eq!(t.visible_name("m1"), "b");
    assert_eq!(t.focused(), Some(b));
    assert_eq!(t.frame(b), r(0.0, 0.0, W, H));
    assert!(is_parked(&t.frame(h[0]), &[FULL]), "a's workspace hidden");
    // A further window of the running app: one of its own too (what
    // own-workspace has always done).
    let b2 = t.open("com.b", "b2", 100.0);
    assert_eq!(ws_name_of(&t, b2), "b-2");
    // Moved in beside b (alt+shift+m, b): tiled there as a split, shown,
    // and the workspace it left is gone.
    t.ok("move-node-to-workspace b");
    assert_eq!(
        t.visible_name("m1"),
        "b",
        "the window's new workspace shows"
    );
    assert!(t.r.model.find("b-2").is_none(), "the emptied one is gone");
    assert_eq!(t.tiles_in(t.ws_of(b)), [b, b2]);
    assert_eq!(t.focused(), Some(b2));
    assert_eq!(t.frame(b), r(0.0, 0.0, 500.0, H));
    assert_eq!(t.frame(b2), r(500.0, 0.0, 500.0, H));
    // b moved in beside a: b still has b2, so it stays and shows.
    t.focus(b);
    t.ok("move-node-to-workspace a");
    assert_eq!(t.visible_name("m1"), "b");
    assert_eq!(t.tiles_in(t.ws_of(h[0])), [h[0], b]);
    // b2 after it: b empties, a shows with all three, b is gone.
    t.focus(b2);
    t.ok("move-node-to-workspace a");
    assert_eq!(t.visible_name("m1"), "a");
    assert!(t.r.model.find("b").is_none());
    assert_eq!(t.tiles_in(t.ws_of(h[0])).len(), 3);
    assert_eq!(t.focused(), Some(b2));
    assert_in_slots(&mut t);
}

#[test]
fn a_rule_wins_over_a_program_s_own_workspace() {
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut c = cfg_default();
    c.workspaces.app_workspaces = vec!["zoom".into()];
    let mut t = start(f, c, None);
    t.focus(h[0]);
    let z = open_app(&mut t, "us.zoom.xos", "zoom.us", "meeting");
    assert_eq!(ws_name_of(&t, z), "zoom", "the rule's workspace");
    assert_eq!(t.visible_name("m1"), "a", "a rule does not take you there");
    let z2 = open_app(&mut t, "us.zoom.xos", "zoom.us", "chat");
    assert_eq!(t.ws_of(z2), t.ws_of(z), "its next window joins it");
    // Emptied, the rule's workspace stays for the app's next window.
    t.fake().remove_window(z);
    t.fake().remove_window(z2);
    t.settle();
    assert!(t.r.model.find("zoom").is_some());
}

#[test]
fn closing_a_workspace_s_last_window_lets_it_go_but_never_the_monitor_s_last() {
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg_default(), None);
    t.focus(h[0]);
    let b = t.open("com.b", "b", 100.0);
    assert_eq!(t.visible_name("m1"), "b");
    let log = log_of(|| {
        t.fake().remove_window(b);
        t.settle();
    });
    assert_eq!(t.visible_name("m1"), "a", "back to the one shown before");
    assert!(t.r.model.find("b").is_none());
    assert_eq!(t.focused(), Some(h[0]));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    assert!(
        log.contains("workspace: its last window went; showing another and letting it go"),
        "{log}"
    );
    // The monitor's only workspace stays, empty.
    t.fake().remove_window(h[0]);
    t.settle();
    assert_eq!(t.visible_name("m1"), "a");
    // A workspace made or named by hand stays too, and so does a
    // `persistent` one: emptied, still shown.
    let c = t.open("com.c", "c", 100.0);
    t.ok("move-node-to-workspace --create --focus-follows-window notes");
    assert_eq!(t.visible_name("m1"), "notes");
    t.fake().remove_window(c);
    t.settle();
    assert_eq!(t.visible_name("m1"), "notes");
    // The keys that switch by name make a gone workspace afresh.
    t.ok("workspace 2");
    assert_eq!(t.visible_name("m1"), "2");
}

#[test]
fn emptied_workspaces_do_not_flap_through_a_lock_or_a_dock() {
    use crate::platform::SessionEvent as S;
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", W + 100.0)],
    );
    let mut t = start(f, cfg_default(), None);
    t.focus(h[0]);
    let b = t.open("com.b", "b", 100.0);
    assert_eq!(t.visible_name("m1"), "b");
    t.ok("workspace-new notes");
    t.ok("workspace b");
    // Closed while the screen is locked: nothing switches until the
    // session is back, and then nothing switches either (the put back
    // shows what was shown); it goes when it is left.
    session(&mut t, S::Locked);
    t.fake().remove_window(b);
    t.settle();
    assert_eq!(t.visible_name("m1"), "b", "no switch while away");
    session(&mut t, S::Unlocked);
    t.elapse(super::SESSION_SETTLE);
    t.settle();
    t.elapse(super::REASSERT_AFTER);
    t.settle();
    assert_eq!(t.visible_name("m1"), "b");
    t.ok("workspace a");
    assert!(t.r.model.find("b").is_none(), "gone once left");
    // Undocked and docked with an empty kept workspace about: it stays
    // with the desk it was made on and is back with it (the daemon
    // restores the desk's file), and nothing flaps.
    t.elapse(super::DESK_FILE_AFTER);
    t.out.clear();
    t.replug(vec![mon("m1", 0.0)]);
    assert!(t.r.model.find("notes").is_none(), "left with its desk");
    let filed = t
        .out
        .iter()
        .find_map(|o| match o {
            Outcome::DeskChanged { saved, .. } => saved.clone(),
            _ => None,
        })
        .expect("the desk left is filed");
    t.replug(vec![mon("m1", 0.0), mon("m2", W)]);
    let out = t.r.restore_desk(*filed, false, t.now);
    t.out.extend(out);
    t.settle();
    t.elapse(super::REASSERT_AFTER);
    t.settle();
    assert!(t.r.model.find("notes").is_some(), "kept, empty");
    assert_eq!(t.visible_name("m1"), "a");
    assert_in_slots(&mut t);
}

#[test]
fn a_restore_with_empty_workspaces_keeps_them_while_their_windows_are_awaited() {
    // A saved layout with an empty workspace made by hand, and one whose
    // window has not come yet: neither goes while the restore waits, and
    // a window closed meanwhile switches nothing.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.mail", "inbox", 300.0)],
    );
    let mut t = start(f, cfg_default(), None);
    t.focus(h[1]);
    t.ok("move-node-to-workspace --create mail");
    t.ok("workspace-new notes");
    t.ok("workspace 1");
    let saved = t.r.snapshot();
    // The mail window closes; its app keeps running.
    t.fake().remove_window(h[1]);
    t.settle();
    t.calls();
    let out = t.r.restore(saved, t.now);
    t.out.extend(out);
    t.settle();
    assert!(t.r.restore.is_some(), "mail's window awaited");
    let mail =
        t.r.model
            .find("mail")
            .expect("the awaited window's workspace");
    assert!(t.r.model.find("notes").is_some(), "the empty one kept");
    t.ok("workspace mail");
    t.ok("workspace 1");
    assert_eq!(t.r.model.find("mail"), Some(mail), "a placeholder holds it");
    // A window closed while the restore runs switches nothing.
    let b = t.open("com.b", "b", 100.0);
    let shown = t.visible_name("m1");
    t.fake().remove_window(b);
    t.settle();
    assert_eq!(t.visible_name("m1"), shown);
    // The inbox comes back: into its slot.
    let pid =
        t.r.apps
            .iter()
            .find_map(|(&p, a)| (a.info.bundle_id.as_deref() == Some("com.mail")).then_some(p));
    let inbox = t
        .fake()
        .add_window(pid.unwrap(), "inbox", r(100.0, 100.0, 300.0, 300.0));
    t.settle();
    assert_eq!(t.ws_of(inbox), mail);
}

#[test]
fn a_window_moved_out_of_its_own_workspace_is_followed_there_not_to_the_one_before() {
    // Shown before was a; the window went into b. Showing a would leave
    // the window just moved out of sight.
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg_default(), None);
    t.focus(h[0]);
    let b = t.open("com.b", "b", 100.0);
    let c = t.open("com.c", "c", 100.0);
    assert_eq!(ws_name_of(&t, b), "b");
    assert_eq!(ws_name_of(&t, c), "c");
    t.ok("workspace a");
    t.ok("workspace c");
    t.ok("move-node-to-workspace b");
    assert_eq!(t.visible_name("m1"), "b");
    assert_eq!(t.tiles_in(t.ws_of(b)), [b, c]);
    assert_eq!(t.focused(), Some(c));
    assert!(t.r.model.find("c").is_none());
}

// ---- own workspaces: names, notifications, what is left behind -----------

/// Own workspaces on, the user on `a` (focused) of a one-monitor desk.
fn own_desk() -> (T, Vec<WindowHandle>) {
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg_default(), None);
    t.focus(h[0]);
    (t, h)
}

#[test]
fn an_own_workspace_is_named_after_its_app_and_says_so_in_the_log() {
    // "the workspaces created just dont say the program name": they were
    // `5`, `3`, `4`.
    let (mut t, h) = own_desk();
    assert_eq!(ws_name_of(&t, h[0]), "a", "a start names the first too");
    let log = log_of(|| {
        let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
        assert_eq!(ws_name_of(&t, page), "chrome");
        assert_eq!(t.visible_name("m1"), "chrome", "shown");
        assert_eq!(t.focused(), Some(page));
    });
    assert!(
        log.contains("own workspace: given")
            && log.contains("app=com.google.Chrome")
            && log.contains("subrole=AXStandardWindow")
            && log.contains("size=300x300")
            && log.contains("workspace=chrome"),
        "{log}"
    );
    assert!(!log.contains("page"), "never the title: {log}");
    // Another app whose name ends the same way: `chrome-2`.
    let other = open_app(&mut t, "com.example.chrome", "Other Chrome", "x");
    assert_eq!(ws_name_of(&t, other), "chrome-2");
    assert_eq!(t.visible_name("m1"), "chrome-2");
}

#[test]
fn own_workspace_gives_a_second_window_of_a_running_app_a_workspace_of_its_own_too() {
    // `own-workspace`: a window each, as 2.0.0 and one window each do
    // (the user asked for "one workspace for each open window"). Under
    // `ask`, the default, it joins the program instead.
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg_own_default(), None);
    t.focus(h[0]);
    let one = open_app(&mut t, "com.google.Chrome", "Google Chrome", "one");
    let two = open_app(&mut t, "com.google.Chrome", "Google Chrome", "two");
    assert_eq!(ws_name_of(&t, one), "chrome");
    assert_eq!(ws_name_of(&t, two), "chrome-2");
    assert_eq!(t.visible_name("m1"), "chrome-2");
    assert_eq!(t.frame(two), r(0.0, 0.0, W, H));
    // The first window closed: `chrome` goes (hidden, empty), and the
    // next window takes the name back.
    t.fake().remove_window(one);
    t.settle();
    assert!(t.r.model.find("chrome").is_none());
    let three = open_app(&mut t, "com.google.Chrome", "Google Chrome", "three");
    assert_eq!(ws_name_of(&t, three), "chrome");
}

#[test]
fn an_empty_workspace_you_made_with_the_app_s_name_takes_its_window_and_stays() {
    // "the names on the screenshot are the ones i created at work": an
    // empty `chrome` sat beside the `5` Chrome went to.
    let (mut t, h) = own_desk();
    t.ok("workspace-new chrome");
    t.ok("workspace a");
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    let chrome = t.r.model.find("chrome").unwrap();
    assert_eq!(t.ws_of(page), chrome, "into the one you made");
    assert!(t.r.model.find("chrome-2").is_none());
    assert_eq!(t.visible_name("m1"), "chrome");
    assert!(t.r.model.is_kept(chrome), "still yours");
    // Emptied, it stays: you made it.
    t.fake().remove_window(page);
    t.settle();
    assert_eq!(t.r.model.find("chrome"), Some(chrome));
    t.ok("workspace a");
    assert_eq!(
        t.r.model.find("chrome"),
        Some(chrome),
        "hidden and empty too"
    );
    assert_eq!(t.focused(), Some(h[0]));
    // A workspace of that name with a window in it is not empty: under
    // `ask` the next Chrome window joins Chrome there; under
    // `own-workspace` it gets `chrome-2`.
    let one = open_app(&mut t, "com.google.Chrome", "Google Chrome", "one");
    assert_eq!(t.ws_of(one), chrome);
    let two = open_app(&mut t, "com.google.Chrome", "Google Chrome", "two");
    assert_eq!(t.ws_of(two), chrome, "ask: where Chrome is");
    t.r.cfg.workspaces.new_window = tatami_config::NewWindow::OwnWorkspace;
    let three = open_app(&mut t, "com.google.Chrome", "Google Chrome", "three");
    assert_eq!(ws_name_of(&t, three), "chrome-2");
}

#[test]
fn an_empty_workspace_of_the_app_s_name_on_another_monitor_is_used_and_shown_there() {
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", W + 100.0)],
    );
    let mut t = start(f, cfg_default(), None);
    // `chrome` made on m2 and left hidden there; the user works on m1.
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.focus(h[1]);
    t.ok("workspace-new chrome");
    t.ok("workspace c");
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    let chrome = t.r.model.find("chrome").unwrap();
    assert_eq!(t.r.ws_monitor(chrome), t.mon_id("m2"));
    // Chrome opens on m1: into `chrome` on m2, shown there, focused, like
    // a rule that follows its windows; m1 keeps what it showed.
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    assert_eq!(t.ws_of(page), chrome);
    assert_eq!(t.visible_name("m2"), "chrome");
    assert_eq!(t.visible_name("m1"), "a");
    assert_eq!(t.focused(), Some(page));
    assert_eq!(t.frame(page), r(W, 0.0, W, H), "laid out on m2");
}

#[test]
fn a_notification_gets_no_workspace_no_tile_and_switches_nothing() {
    // "i think notifications are becoming a workspace": a toast says it
    // is a standard window; the window server keeps it above the normal
    // layer, and that is what tells it from a document.
    let (mut t, h) = own_desk();
    let teams = open_app(&mut t, "com.microsoft.teams2", "Microsoft Teams", "chat");
    assert_eq!(ws_name_of(&t, teams), "teams");
    t.ok("workspace a");
    t.focus(h[0]);
    let workspaces = t.r.model.all().len();
    let pid = t.r.wins[t.r.by_handle[&teams]].w.pid;
    let spot = r(680.0, 40.0, 300.0, 90.0);
    let log = log_of(|| {
        let toast = t.fake().add_toast(pid, spot);
        t.settle();
        assert!(!t.r.by_handle.contains_key(&toast), "not managed");
        assert_eq!(t.frame(toast), spot, "left where its app put it");
        // Dismissed: nothing to undo.
        t.fake().remove_window(toast);
        t.settle();
    });
    assert_eq!(t.visible_name("m1"), "a", "nothing switched");
    assert_eq!(t.r.model.all().len(), workspaces, "no workspace made");
    assert_eq!(t.focused(), Some(h[0]));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a keeps the screen");
    assert!(
        log.contains("not managed: the window is above the normal window layer")
            && log.contains("app=com.microsoft.teams2")
            && log.contains("size=300x90"),
        "{log}"
    );
    assert!(!log.contains("New message"), "never the title: {log}");
    // Seen again by a scan, it is said once.
    let toast = t.fake().add_toast(pid, spot);
    t.settle();
    let again = log_of(|| t.ok("enable"));
    assert!(!t.r.by_handle.contains_key(&toast));
    assert!(!again.contains("not managed"), "{again}");
}

#[test]
fn with_new_window_tile_a_notification_is_not_tiled_either() {
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let pid = t.r.wins[t.r.by_handle[&h[0]]].w.pid;
    let toast = t.fake().add_toast(pid, r(680.0, 40.0, 300.0, 90.0));
    t.settle();
    assert!(!t.r.by_handle.contains_key(&toast));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "a is not split");
    // An ordinary window still tiles into the visible workspace, which
    // keeps its number: no workspace of its own under `tile`.
    let b = t.open("com.b", "b", 100.0);
    assert_eq!(ws_name_of(&t, b), "1");
    assert_eq!(t.r.model.all().len(), 1);
    assert_eq!(t.frame(b).w + t.frame(h[0]).w, W);
}

#[test]
fn the_last_window_of_an_own_workspace_going_leaves_nothing_on_screen() {
    // "when i dismiss them they leave a border": the overview's outline
    // stayed around a window that was gone, and the list still named it.
    let (mut t, h) = own_desk();
    // `a` shares its workspace, so its outline is not b's full screen.
    let c = t.open("com.c", "c", 100.0);
    t.ok("move-node-to-workspace a --focus-follows-window");
    assert_eq!(t.tiles_in(t.ws_of(h[0])), [h[0], c]);
    t.focus(h[0]);
    let b = t.open("com.b", "b", 100.0);
    assert_eq!(t.visible_name("m1"), "b");
    t.ok("overview");
    let bid = t.r.by_handle[&b];
    assert_eq!(
        t.r.overview_items.get(t.r.overview_sel),
        Some(&OverviewItem::Window(bid)),
        "the highlight on b"
    );
    let b_frame = t.frame(b);
    assert_eq!(
        t.calls()
            .into_iter()
            .rfind(|c| matches!(c, FakeCall::Mark(_))),
        Some(FakeCall::Mark(Some(b_frame))),
        "b outlined"
    );
    t.fake().remove_window(b);
    t.settle();
    assert!(t.r.model.find("b").is_none(), "its workspace is gone");
    assert_eq!(t.visible_name("m1"), "a", "the one shown before");
    assert_eq!(t.focused(), Some(h[0]), "focus on a live window");
    assert!(t.r.overview, "the overview stays up");
    assert!(
        !t.r.overview_items.contains(&OverviewItem::Window(bid)),
        "and no longer lists b"
    );
    let mark = t
        .calls()
        .into_iter()
        .rfind(|c| matches!(c, FakeCall::Mark(_)));
    assert_ne!(mark, None, "the outline was drawn again");
    assert_ne!(
        mark,
        Some(FakeCall::Mark(Some(b_frame))),
        "not around where b was"
    );
}

#[test]
fn a_window_its_app_puts_away_gives_back_the_screen_and_the_focus() {
    // A notification or Teams' main window put away rather than closed:
    // the window server still lists it, off screen. Its workspace stayed
    // shown, empty, with the focus on a window nobody could see.
    let (mut t, h) = own_desk();
    let b = t.open("com.b", "b", 100.0);
    assert_eq!(t.visible_name("m1"), "b");
    assert_eq!(t.focused(), Some(b));
    t.fake().set_hidden(b, true);
    t.elapse(super::APP_SCAN_EVERY);
    t.elapse(super::APP_SCAN_EVERY);
    t.settle();
    assert_eq!(t.visible_name("m1"), "a", "back to the one shown before");
    assert_eq!(t.focused(), Some(h[0]));
    assert!(
        t.r.model.find("b").is_some(),
        "b's workspace waits, hidden, for it"
    );
    // Shown again and reached for: back on its workspace.
    t.fake().set_hidden(b, false);
    t.focus(b);
    assert_eq!(t.visible_name("m1"), "b");
    assert_eq!(t.frame(b), r(0.0, 0.0, W, H));
    // Minimised, the same: the screen and the focus go back, and the
    // Dock bringing it back (macOS focuses it) shows its workspace again.
    t.event(PlatformEvent::WindowMinimized(b, true));
    assert_eq!(t.visible_name("m1"), "a");
    assert_eq!(t.focused(), Some(h[0]));
    t.event(PlatformEvent::WindowMinimized(b, false));
    t.focus(b);
    assert_eq!(t.visible_name("m1"), "b");
    assert_eq!(t.focused(), Some(b));
    assert_eq!(t.frame(b), r(0.0, 0.0, W, H));
}

#[test]
fn a_restore_s_slot_wins_and_leaves_no_workspace_named_for_the_window() {
    // A start with a saved layout: each window goes to its slot. The
    // shown workspace is not renamed for it and nothing named after its
    // app is left behind.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.b", "b", 400.0)],
    );
    let mut t = start(f, cfg(), None);
    t.focus(h[1]);
    t.ok("move-node-to-workspace --create work");
    let saved = t.r.snapshot();
    let (f, _) = fake_with(vec![mon("m1", 0.0)], &[]);
    let mut t = start(f, cfg_default(), Some(saved));
    assert!(t.r.restore.is_some(), "both slots wait");
    let a = open_app(&mut t, "com.a", "a", "a");
    let b = open_app(&mut t, "com.b", "b", "b");
    assert_eq!(ws_name_of(&t, a), "1");
    assert_eq!(ws_name_of(&t, b), "work");
    let mut names: Vec<String> =
        t.r.model
            .all()
            .into_iter()
            .map(|w| t.r.model.name_of(w).unwrap().to_string())
            .collect();
    names.sort();
    assert_eq!(names, ["1", "work"]);
}

// ---- a workspace made by hand belongs to the desk it was made on -----------

/// The office: the laptop's panel and a monitor beside it, `a` on the
/// laptop and `c` on the monitor, own workspaces on.
fn office() -> (T, Vec<WindowHandle>) {
    let (f, h) = fake_with(
        vec![laptop("lap", 0.0), mon("ext", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", W + 100.0)],
    );
    let mut c = cfg_own_default();
    c.workspaces.one_window_each = tatami_config::OneWindowEach::Never;
    let mut t = start(f, c, None);
    t.focus(h[0]);
    (t, h)
}

fn filed_desk(t: &T) -> Option<SavedState> {
    t.out.iter().rev().find_map(|o| match o {
        Outcome::DeskChanged { saved, .. } => saved.as_deref().cloned(),
        _ => None,
    })
}

#[test]
fn an_empty_workspace_made_by_hand_stays_with_its_desk_and_is_back_with_it() {
    // "it shows the 4 titles i created at work ... they still show up at
    // home": made at the office, empty, carried home by the unplug.
    let (mut t, h) = office();
    pointer_on(&mut t, 100.0);
    t.ok("workspace-new notes"); // on the laptop, which goes home too
    t.focus(h[1]);
    pointer_on(&mut t, W + 100.0);
    t.ok("workspace-new chat"); // on the office monitor
    pointer_on(&mut t, 100.0);
    t.focus(h[0]);
    t.ok("workspace a");
    let office_id = t.r.desk_id();
    t.out.clear();
    // Home, never seen: only the laptop (first arrival, no file).
    t.replug(vec![laptop("lap", 0.0)]);
    assert!(t.r.model.find("chat").is_none(), "not at home");
    assert!(t.r.model.find("notes").is_none(), "not at home either");
    let filed = filed_desk(&t).expect("filed: it has workspaces to keep");
    assert_eq!(filed.desk_id(), office_id);
    let kept: Vec<&str> = filed
        .monitors
        .iter()
        .flat_map(|m| m.workspaces.iter())
        .filter(|w| w.keep)
        .map(|w| w.name.as_str())
        .collect();
    assert!(
        kept.contains(&"chat") && kept.contains(&"notes"),
        "{kept:?}"
    );
    // Both windows came along; nothing is left without a workspace.
    assert_eq!(t.r.ws_monitor(t.ws_of(h[1])), t.mon_id("lap"));
    assert_in_slots(&mut t);
    // Back at the office: the daemon restores its file, and both are
    // back where they were, still yours.
    t.replug(vec![laptop("lap", 0.0), mon("ext", W)]);
    let out = t.r.restore_desk(filed, false, t.now);
    t.out.extend(out);
    t.settle();
    let chat = t.r.model.find("chat").expect("chat is back");
    let notes = t.r.model.find("notes").expect("notes is back");
    assert!(t.r.model.is_kept(chat) && t.r.model.is_kept(notes));
    assert_eq!(t.r.ws_monitor(chat), t.mon_id("ext"));
    assert_eq!(t.r.ws_monitor(notes), t.mon_id("lap"));
}

#[test]
fn a_saved_desk_shows_its_own_empty_workspaces_and_not_the_others() {
    let (mut t, h) = office();
    // Home's own file, with an empty `reading` made there.
    t.replug(vec![laptop("lap", 0.0)]);
    t.ok("workspace-new reading");
    t.ok("workspace a");
    t.out.clear();
    t.replug(vec![laptop("lap", 0.0), mon("ext", W)]);
    let home = filed_desk(&t).expect("home filed");
    assert!(
        t.r.model.find("reading").is_none(),
        "home's, not the office's"
    );
    // At the office, `chat` made; home again, with home's file.
    t.focus(h[1]);
    t.ok("workspace-new chat");
    t.focus(h[0]);
    t.r.set_desks(vec![home.desk_info()]);
    t.replug(vec![laptop("lap", 0.0)]);
    let out = t.r.restore_desk(home, false, t.now);
    t.out.extend(out);
    t.settle();
    assert!(t.r.model.find("reading").is_some(), "home's own, as saved");
    assert!(t.r.model.find("chat").is_none(), "the office's stays there");
}

#[test]
fn a_workspace_made_by_hand_with_a_window_travels_with_it() {
    let (mut t, h) = office();
    t.focus(h[1]);
    t.ok("move-node-to-workspace --create mail");
    let mail = t.r.model.find("mail").unwrap();
    assert!(t.r.model.is_kept(mail));
    t.replug(vec![laptop("lap", 0.0)]);
    assert_eq!(t.r.model.find("mail"), Some(mail), "its window keeps it");
    assert_eq!(t.ws_of(h[1]), mail);
    assert_eq!(t.r.ws_monitor(mail), t.mon_id("lap"));
}

#[test]
fn workspaces_the_config_names_are_the_same_on_every_desk() {
    let (mut t, h) = office();
    t.r.cfg.workspaces.persistent = vec!["web".into()];
    t.r.cfg.workspaces.app_workspaces = vec!["zoom".into()];
    t.focus(h[1]);
    t.ok("workspace-new web");
    t.ok("workspace-new zoom");
    t.ok("workspace-new chat");
    t.focus(h[0]);
    t.replug(vec![laptop("lap", 0.0)]);
    assert!(t.r.model.find("web").is_some(), "persistent: global");
    assert!(t.r.model.find("zoom").is_some(), "a rule's: global");
    assert!(
        t.r.model.find("chat").is_none(),
        "made by hand: the office's"
    );
}

#[test]
fn a_restart_on_the_same_desk_keeps_empty_workspaces_made_by_hand() {
    let (mut t, h) = office();
    t.focus(h[1]);
    t.ok("workspace-new chat");
    let saved = t.r.snapshot();
    // The same monitors: state.json (or a hot swap's manifest) as it was.
    let (f, _) = fake_with(
        vec![laptop("lap", 0.0), mon("ext", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", W + 100.0)],
    );
    let t2 = start(f, cfg_own_default(), Some(saved.clone()));
    let chat = t2.r.model.find("chat").expect("kept across a restart");
    assert!(t2.r.model.is_kept(chat));
    // Started at home on the office's state.json (no file for home):
    // the office's empty ones stay the office's.
    let (f, _) = fake_with(
        vec![laptop("lap", 0.0)],
        &[win("com.a", "a", 0.0), win("com.c", "c", 100.0)],
    );
    let t3 = start(f, cfg_own_default(), Some(saved));
    assert!(t3.r.model.find("chat").is_none());
}

#[test]
fn a_lock_s_screens_with_none_then_the_same_ones_leave_everything_in_place() {
    let (mut t, h) = office();
    t.focus(h[1]);
    t.ok("workspace-new chat");
    t.ok("workspace c");
    t.out.clear();
    t.replug(Vec::new());
    t.replug(vec![laptop("lap", 0.0), mon("ext", W)]);
    assert!(filed_desk(&t).is_none(), "no change of desk");
    assert!(t.r.model.find("chat").is_some(), "nothing dropped");
    // The same desk arranged otherwise (the monitor moved to the left,
    // a resolution changed): the same desk, nothing left behind.
    t.replug(vec![laptop("lap", W), mon("ext", 0.0)]);
    assert!(filed_desk(&t).is_none(), "still no change of desk");
    assert!(t.r.model.find("chat").is_some(), "nothing dropped");
}

// ---- a new window opens on the monitor in use --------------------------------

fn pointer_on(t: &mut T, x: f64) {
    t.fake().set_mouse(tatami_protocol::Point { x, y: 100.0 });
}

fn open_app_at(t: &mut T, bundle: &str, name: &str, title: &str, x: f64) -> WindowHandle {
    let pid =
        t.r.apps
            .iter()
            .find_map(|(&pid, a)| (a.info.bundle_id.as_deref() == Some(bundle)).then_some(pid));
    let pid = match pid {
        Some(p) => p,
        None => t.fake().add_app(bundle, name),
    };
    let h = t.fake().add_window(pid, title, r(x, 100.0, 300.0, 300.0));
    t.settle();
    h
}

#[test]
fn a_new_window_gets_its_workspace_on_the_monitor_in_use() {
    // "how monitor was chosen on where to start ... felt a little off":
    // macOS opened it on the laptop; the user was on the other monitor.
    let (mut t, _h) = office();
    pointer_on(&mut t, W + 500.0);
    let page = open_app_at(&mut t, "com.google.Chrome", "Google Chrome", "page", 100.0);
    assert_eq!(ws_name_of(&t, page), "chrome");
    assert_eq!(t.r.ws_monitor(t.ws_of(page)), t.mon_id("ext"));
    assert_eq!(t.visible_name("ext"), "chrome");
    assert_eq!(t.focused(), Some(page));
    assert_eq!(t.frame(page), r(W, 0.0, W, H), "laid out there");
    // No pointer on any monitor: the focused monitor.
    let (mut t, h) = office();
    t.focus(h[1]);
    let page = open_app_at(&mut t, "com.google.Chrome", "Google Chrome", "page", 100.0);
    assert_eq!(t.r.ws_monitor(t.ws_of(page)), t.mon_id("ext"));
}

#[test]
fn an_empty_workspace_of_the_app_s_name_a_rule_or_a_slot_still_wins_over_the_monitor_in_use() {
    let (mut t, h) = office();
    // Your `chrome`, on the laptop; the pointer on the monitor.
    t.ok("workspace-new chrome");
    t.ok("workspace a");
    pointer_on(&mut t, W + 500.0);
    let page = open_app_at(
        &mut t,
        "com.google.Chrome",
        "Google Chrome",
        "page",
        W + 100.0,
    );
    assert_eq!(ws_name_of(&t, page), "chrome");
    assert_eq!(t.r.ws_monitor(t.ws_of(page)), t.mon_id("lap"));
    // A rule's workspace: made where the window opened, as before.
    t.r.cfg.workspaces.app_workspaces = vec!["zoom".into()];
    let meeting = open_app_at(&mut t, "us.zoom.xos", "zoom.us", "Meeting", 100.0);
    assert_eq!(ws_name_of(&t, meeting), "zoom");
    assert_eq!(t.r.ws_monitor(t.ws_of(meeting)), t.mon_id("lap"));
    // A restore's slot: where the layout says.
    let saved = t.r.snapshot();
    let c_ws = ws_name_of(&t, h[1]);
    t.fake().remove_window(h[1]);
    t.settle();
    let out = t.r.restore(saved, t.now);
    t.out.extend(out);
    t.settle();
    pointer_on(&mut t, 100.0);
    let c = open_app_at(&mut t, "com.c", "c", "c", 100.0);
    assert_eq!(ws_name_of(&t, c), c_ws, "into its slot");
    assert_eq!(t.r.ws_monitor(t.ws_of(c)), t.mon_id("ext"));
}

#[test]
fn windows_a_scan_finds_and_tile_mode_stay_on_the_monitor_they_opened_on() {
    // A start: the window is where it is, whatever the pointer.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0)],
    );
    f.set_mouse(tatami_protocol::Point {
        x: W + 500.0,
        y: 100.0,
    });
    let t = start(f, cfg_own_default(), None);
    assert_eq!(t.r.ws_monitor(t.ws_of(h[0])), t.mon_id("m1"));
    // `tile`: into the workspace shown where it opened, as before.
    let (f, h) = fake_with(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[win("com.a", "a", 0.0)],
    );
    let mut t = start(f, cfg(), None);
    t.focus(h[0]);
    pointer_on(&mut t, W + 500.0);
    let b = t.open("com.b", "b", 100.0);
    assert_eq!(t.ws_of(b), t.ws_of(h[0]));
}

// ---- new_window = "ask" (the default) --------------------------------------------

/// The office with the shipped default, the burst after a start over,
/// the pointer on the laptop.
fn ask_office() -> (T, Vec<WindowHandle>) {
    let (f, h) = fake_with(
        vec![laptop("lap", 0.0), mon("ext", W)],
        &[win("com.a", "a", 0.0), win("com.c", "c", W + 100.0)],
    );
    let mut c = cfg_default();
    c.workspaces.one_window_each = tatami_config::OneWindowEach::Never;
    let mut t = start(f, c, None);
    t.elapse(super::ASK_AFTER_START);
    t.settle();
    pointer_on(&mut t, 100.0);
    t.focus(h[0]);
    (t, h)
}

const DOWN_KEY: u16 = 125;
const UP_KEY: u16 = 126;

fn asking(t: &T) -> Option<String> {
    t.r.chooser.as_ref().map(|c| c.label.clone())
}

/// What the platform grabs: every key, or only these chords.
fn grabs_everything(t: &mut T) -> bool {
    matches!(t.fake().key_scope(), Some(crate::KeyScope::All))
}

fn grabs_plain_enter(t: &mut T) -> bool {
    match t.fake().key_scope() {
        Some(crate::KeyScope::Chords(c)) => c
            .iter()
            .any(|c| c.key == tatami_keymap::KeyName::Enter && c.mods == tatami_keymap::Mods::NONE),
        Some(crate::KeyScope::All) => true,
        None => false,
    }
}

/// The keyboard is the user's again: not every key, not the chooser's.
fn keys_released(t: &mut T) {
    assert!(t.r.chooser.is_none() && !t.r.overview);
    assert!(!grabs_everything(t));
    assert!(!grabs_plain_enter(t), "the chooser's keys are let go");
}

/// Highlight the chooser's line for `item` and press Enter.
fn choose(t: &mut T, item: super::OverviewItem) {
    let at =
        t.r.overview_items
            .iter()
            .position(|&i| i == item)
            .expect("listed");
    for _ in 0..at {
        assert_eq!(t.key(press(DOWN_KEY)), KeyDisposition::Swallow);
    }
    assert_eq!(t.key(press(ENTER)), KeyDisposition::Swallow);
    t.drain();
    t.settle();
}

#[test]
fn ask_is_the_default_and_places_at_once_then_asks_where_you_are() {
    assert_eq!(
        Config::default().workspaces.new_window,
        tatami_config::NewWindow::Ask
    );
    let (mut t, h) = ask_office();
    t.calls();
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    // Placed as own-workspace places it, shown, focused, laid out.
    assert_eq!(ws_name_of(&t, page), "chrome");
    assert_eq!(t.visible_name("lap"), "chrome");
    assert_eq!(t.focused(), Some(page));
    assert_eq!(t.frame(page), r(0.0, 0.0, W, H));
    assert!(is_parked(
        &t.frame(h[0]),
        &[r(0.0, 0.0, W, H), r(W, 0.0, W, H)]
    ));
    // Asked, on the monitor in use, with only its own keys taken.
    assert_eq!(asking(&t).as_deref(), Some("Google Chrome"));
    assert!(t.calls().contains(&FakeCall::OverlayOn("lap".into())));
    assert!(!grabs_everything(&mut t), "typing is not taken");
    assert!(grabs_plain_enter(&mut t));
    // The lines: keep first, then each monitor's workspaces with their
    // programs, and a new workspace on the other monitor.
    let (rows, items) = t.r.overview_rows();
    assert_eq!(items[0], super::OverviewItem::Keep);
    assert!(
        rows[0].desc.contains("keep: new workspace chrome on"),
        "{:?}",
        rows[0].desc
    );
    let a_ws = t.ws_of(h[0]);
    assert!(items.contains(&super::OverviewItem::Workspace(a_ws)));
    assert!(!items.contains(&super::OverviewItem::Workspace(t.ws_of(page))));
    assert!(items.contains(&super::OverviewItem::NewOn(t.mon_id("ext"))));
    assert!(!items.contains(&super::OverviewItem::NewOn(t.mon_id("lap"))));
    let text: Vec<&str> = rows.iter().map(|r| r.desc.as_str()).collect();
    assert!(
        text.iter().any(|d| d.trim_start().starts_with("a  a")),
        "{text:?}"
    );
    assert!(
        text.iter().any(|d| d.contains("new workspace on")),
        "{text:?}"
    );
}

#[test]
fn ask_into_a_workspace_moves_the_program_in_as_a_split_and_its_own_goes() {
    let (mut t, h) = ask_office();
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    let a_ws = t.ws_of(h[0]);
    choose(&mut t, super::OverviewItem::Workspace(a_ws));
    assert_eq!(t.ws_of(page), a_ws);
    assert_eq!(t.tiles_in(a_ws), [h[0], page]);
    assert!(t.r.model.find("chrome").is_none(), "the emptied one went");
    assert_eq!(t.visible_name("lap"), "a");
    assert_eq!(t.focused(), Some(page));
    assert_eq!(t.frame(page), r(500.0, 0.0, 500.0, H));
    keys_released(&mut t);
}

#[test]
fn ask_a_new_workspace_on_another_monitor_takes_the_whole_screen_there() {
    let (mut t, h) = ask_office();
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    let ext = t.mon_id("ext");
    choose(&mut t, super::OverviewItem::NewOn(ext));
    assert_eq!(ws_name_of(&t, page), "chrome");
    assert_eq!(t.r.ws_monitor(t.ws_of(page)), ext);
    assert_eq!(t.visible_name("ext"), "chrome");
    assert_eq!(t.frame(page), r(W, 0.0, W, H));
    assert_eq!(
        t.visible_name("lap"),
        "a",
        "the laptop shows what it showed"
    );
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    assert!(is_parked(
        &t.frame(h[1]),
        &[r(0.0, 0.0, W, H), r(W, 0.0, W, H)]
    ));
    keys_released(&mut t);
}

#[test]
fn ask_esc_another_key_or_no_key_keeps_it_where_it_is() {
    let (mut t, _h) = ask_office();
    // Esc.
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    assert!(asking(&t).is_some());
    assert_eq!(t.key(press(ESC)), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(ws_name_of(&t, page), "chrome");
    keys_released(&mut t);
    // Typing: the key goes on to the app, and the chooser goes.
    let note = open_app(&mut t, "com.apple.Notes", "Notes", "n");
    assert!(asking(&t).is_some());
    assert_eq!(t.key(press(K_H)), KeyDisposition::Pass);
    t.drain();
    assert_eq!(ws_name_of(&t, note), "notes");
    keys_released(&mut t);
    // A chord: the chooser goes before the leader is seen.
    let _x = open_app(&mut t, "com.x", "Xcode", "x");
    assert!(asking(&t).is_some());
    t.key(RawKeyEvent::Flags { mods: alt() });
    assert!(asking(&t).is_none());
    t.key(RawKeyEvent::Flags {
        mods: Mods::default(),
    });
    t.drain();
    keys_released(&mut t);
    // No key: gone after CHOOSER_FOR; a key of its own starts it again.
    let mail = open_app(&mut t, "com.apple.mail", "Mail", "inbox");
    t.elapse(super::CHOOSER_FOR - Duration::from_secs(1));
    assert_eq!(t.key(press(DOWN_KEY)), KeyDisposition::Swallow);
    assert_eq!(t.key(press(UP_KEY)), KeyDisposition::Swallow);
    t.elapse(super::CHOOSER_FOR - Duration::from_secs(1));
    assert!(asking(&t).is_some(), "the wait started again");
    t.elapse(Duration::from_secs(1));
    assert!(asking(&t).is_none(), "gone by itself");
    t.settle();
    assert_eq!(ws_name_of(&t, mail), "mail");
    keys_released(&mut t);
}

#[test]
fn ask_alt_slash_puts_the_chooser_away_and_opens_the_help_on_its_keys() {
    let (mut t, _h) = ask_office();
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    assert!(asking(&t).is_some());
    let hint = t.r.overview_content().exit_hint;
    assert_eq!(hint, "↑↓ move  Enter put it there  Esc keep  alt+/ keys");
    // alt goes down first (the chooser goes), then `/`.
    t.key(RawKeyEvent::Flags { mods: alt() });
    assert!(asking(&t).is_none());
    assert_eq!(t.key(down(K_SLASH, alt())), KeyDisposition::Swallow);
    t.drain();
    assert_eq!(ws_name_of(&t, page), "chrome", "kept where it is");
    let v = t.r.help_view.as_ref().expect("the help is open");
    let vis = v.nav.visible(&v.help);
    assert_eq!(vis.topics[0].title, "Here: chooser");
    assert!(vis.rows.iter().any(|r| r.row.keys == "Enter"));
    t.key(down(K_ESC, Mods::default()));
    t.drain();
    assert!(t.r.help_view.is_none());
    // Any other chord drops it: the next alt+/ opens on the everyday keys.
    let _n = open_app(&mut t, "com.apple.Notes", "Notes", "n");
    t.key(RawKeyEvent::Flags { mods: alt() });
    t.key(down(K_W, alt()));
    t.key(down(K_ESC, Mods::default()));
    t.drain();
    assert_eq!(t.key(down(K_SLASH, alt())), KeyDisposition::Swallow);
    t.drain();
    let v = t.r.help_view.as_ref().expect("the help is open");
    assert_eq!(v.nav.visible(&v.help).topics[0].title, "Here: windows");
}

#[test]
fn ask_the_program_s_windows_going_close_the_chooser_after_a_grace() {
    let (mut t, _h) = ask_office();
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    t.fake().remove_window(page);
    t.settle();
    assert!(asking(&t).is_some(), "a moment for the next window");
    t.elapse(super::CHOOSER_GRACE);
    t.settle();
    assert!(asking(&t).is_none(), "nothing came: gone");
    keys_released(&mut t);
}

#[test]
fn ask_a_splash_window_replaced_by_the_real_one_is_still_placeable() {
    let (mut t, h) = ask_office();
    let splash = open_app(&mut t, "us.zoom.xos", "zoom.us", "launching");
    let until = t.r.chooser.as_ref().unwrap().until;
    t.fake().remove_window(splash);
    t.settle();
    assert!(asking(&t).is_some());
    t.elapse(Duration::from_secs(1));
    let meeting = open_app(&mut t, "us.zoom.xos", "zoom.us", "Meeting");
    assert_eq!(
        asking(&t).as_deref(),
        Some("zoom.us"),
        "asks about this one"
    );
    assert_eq!(t.r.chooser.as_ref().unwrap().ws, t.ws_of(meeting));
    assert_eq!(
        t.r.chooser.as_ref().unwrap().until,
        until,
        "its clock runs on: never past CHOOSER_FOR from the first window"
    );
    t.elapse(super::CHOOSER_GRACE);
    t.settle();
    assert!(asking(&t).is_some(), "no grace any more: it has a window");
    let a_ws = t.ws_of(h[0]);
    choose(&mut t, super::OverviewItem::Workspace(a_ws));
    assert_eq!(t.ws_of(meeting), a_ws);
    keys_released(&mut t);
}

#[test]
fn ask_a_program_opening_several_windows_at_once_is_asked_once() {
    // "a meeting taking over on a random monitor": Zoom opens two or
    // three windows nearly at once.
    let (mut t, h) = ask_office();
    pointer_on(&mut t, W + 500.0);
    let pid = t.fake().add_app("us.zoom.xos", "zoom.us");
    let meeting = t
        .fake()
        .add_window(pid, "Meeting", r(100.0, 100.0, 300.0, 300.0));
    let controls = t
        .fake()
        .add_window(pid, "Controls", r(500.0, 100.0, 300.0, 300.0));
    let home = t
        .fake()
        .add_window(pid, "Zoom", r(200.0, 100.0, 300.0, 300.0));
    t.settle();
    let ws = t.ws_of(meeting);
    assert_eq!(t.r.model.name_of(ws), Some("zoom-us"));
    assert_eq!(t.r.ws_monitor(ws), t.mon_id("ext"), "the monitor in use");
    let mut tiles = t.tiles_in(ws);
    tiles.sort();
    let mut want = vec![meeting, controls, home];
    want.sort();
    assert_eq!(tiles, want, "one workspace, three tiles");
    assert!(t.r.model.find("zoom-us-2").is_none());
    assert_eq!(t.r.chooser.as_ref().map(|c| c.ws), Some(ws), "one question");
    // The answer moves the launch as a whole.
    let a_ws = t.ws_of(h[0]);
    choose(&mut t, super::OverviewItem::Workspace(a_ws));
    for w in [meeting, controls, home] {
        assert_eq!(t.ws_of(w), a_ws);
    }
    assert!(t.r.model.find("zoom-us").is_none());
    assert_eq!(t.visible_name("lap"), "a");
    // A window of Zoom's after the answer follows the program there.
    let chat = open_app(&mut t, "us.zoom.xos", "zoom.us", "Chat");
    assert_eq!(t.ws_of(chat), a_ws);
    assert!(asking(&t).is_none());
    keys_released(&mut t);
}

#[test]
fn ask_another_program_s_first_window_replaces_the_question() {
    let (mut t, _h) = ask_office();
    let page = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    let first = t.r.chooser.as_ref().unwrap().until;
    t.elapse(Duration::from_secs(2));
    let meeting = open_app(&mut t, "us.zoom.xos", "zoom.us", "Meeting");
    assert_eq!(asking(&t).as_deref(), Some("zoom.us"));
    assert!(t.r.chooser.as_ref().unwrap().until > first, "its own clock");
    assert_eq!(ws_name_of(&t, page), "chrome", "Chrome kept its default");
    assert_eq!(ws_name_of(&t, meeting), "zoom-us");
    assert!(!grabs_everything(&mut t));
}

#[test]
fn ask_a_later_window_of_a_running_program_joins_it_without_asking() {
    // "if chrome is open and click on a link new window should go to
    // where chrome was running".
    let (mut t, h) = ask_office();
    let one = open_app(&mut t, "com.google.Chrome", "Google Chrome", "one");
    t.key(press(ESC));
    t.drain();
    let chrome = t.ws_of(one);
    // Same monitor, shown: in beside it, focused.
    let two = open_app(&mut t, "com.google.Chrome", "Google Chrome", "two");
    assert_eq!(t.ws_of(two), chrome);
    assert_eq!(t.tiles_in(chrome), [one, two]);
    assert!(asking(&t).is_none(), "not asked again");
    assert_eq!(t.focused(), Some(two));
    // Hidden: shown, on its monitor, with the window focused.
    t.ok("workspace a");
    t.focus(h[0]);
    let three = open_app(&mut t, "com.google.Chrome", "Google Chrome", "three");
    assert_eq!(t.ws_of(three), chrome);
    assert_eq!(t.visible_name("lap"), "chrome");
    assert_eq!(t.focused(), Some(three));
    assert!(asking(&t).is_none());
    // On another monitor, the pointer here: there.
    t.ok("move-workspace-to-monitor right");
    assert_eq!(t.r.ws_monitor(chrome), t.mon_id("ext"));
    t.focus(h[0]);
    pointer_on(&mut t, 100.0);
    let four = open_app(&mut t, "com.google.Chrome", "Google Chrome", "four");
    assert_eq!(t.ws_of(four), chrome);
    assert_eq!(t.focused(), Some(four));
    // Its windows on two workspaces: the one in use last.
    pointer_on(&mut t, W + 100.0);
    t.focus(four);
    t.ok("move-node-to-workspace --create web");
    let web = t.r.model.find("web").unwrap();
    assert_eq!(t.ws_of(four), web);
    // (A click, not the echo of a raise of ours: `RAISE_ECHO_FOR`.)
    t.elapse(super::RAISE_ECHO_FOR);
    t.focus(one);
    let five = open_app(&mut t, "com.google.Chrome", "Google Chrome", "five");
    assert_eq!(t.ws_of(five), chrome, "one was in use last");
    t.elapse(super::RAISE_ECHO_FOR);
    t.focus(four);
    let six = open_app(&mut t, "com.google.Chrome", "Google Chrome", "six");
    assert_eq!(t.ws_of(six), web, "four was in use last");
    // Every window closed: the next launch is a first window again.
    for w in [one, two, three, four, five, six] {
        t.fake().remove_window(w);
    }
    t.settle();
    let again = open_app(&mut t, "com.google.Chrome", "Google Chrome", "again");
    assert_eq!(asking(&t).as_deref(), Some("Google Chrome"));
    assert_eq!(ws_name_of(&t, again), "chrome");
}

#[test]
fn ask_never_for_a_burst_a_rule_a_float_a_notification_a_restore_or_a_lock() {
    // A start: the windows found, and those that open in the burst after.
    let (f, h) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg_default(), None);
    assert!(asking(&t).is_none(), "found by a scan");
    let early = open_app(&mut t, "com.google.Chrome", "Google Chrome", "page");
    assert_eq!(ws_name_of(&t, early), "chrome", "placed all the same");
    assert!(asking(&t).is_none(), "just started");
    t.elapse(super::ASK_AFTER_START);
    t.settle();
    t.focus(h[0]);
    // The empty `slack` you made: the place is chosen already.
    t.ok("workspace-new slack");
    t.ok("workspace a");
    let s = open_app(&mut t, "com.tinyspeck.slackmacgap", "Slack", "s");
    assert_eq!(ws_name_of(&t, s), "slack");
    assert!(asking(&t).is_none(), "your own workspace for it");
    t.ok("workspace a");
    // A rule's.
    t.r.cfg.workspaces.app_workspaces = vec!["zoom".into()];
    let _m = open_app(&mut t, "us.zoom.xos", "zoom.us", "Meeting");
    assert!(asking(&t).is_none(), "a rule's workspace");
    // A dialog that floats.
    let pid = t.fake().add_app("com.d", "d");
    let modal = Shape {
        modal: true,
        ..Shape::document()
    };
    t.fake()
        .add_window_with(pid, "Save?", r(350.0, 350.0, 300.0, 150.0), modal);
    t.settle();
    assert!(asking(&t).is_none(), "a float");
    // A notification.
    let pid = t.fake().add_app("com.microsoft.teams2", "Microsoft Teams");
    t.fake().add_toast(pid, r(680.0, 40.0, 300.0, 90.0));
    t.settle();
    assert!(asking(&t).is_none(), "not managed");
    // While a restore is under way.
    let (f, hh) = fake_with(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.mail", "inbox", 300.0)],
    );
    let mut t = start(f, cfg_default(), None);
    t.elapse(super::ASK_AFTER_START);
    t.settle();
    let saved = t.r.snapshot();
    t.fake().remove_window(hh[1]);
    t.settle();
    let out = t.r.restore(saved, t.now);
    t.out.extend(out);
    t.settle();
    assert!(t.r.restore.is_some(), "the inbox awaited");
    let _n = open_app(&mut t, "com.apple.Notes", "Notes", "n");
    assert!(asking(&t).is_none(), "a restore is under way");
    // A lock: the session away.
    let (f, _) = fake_with(vec![mon("m1", 0.0)], &[win("com.a", "a", 0.0)]);
    let mut t = start(f, cfg_default(), None);
    t.elapse(super::ASK_AFTER_START);
    t.settle();
    session(&mut t, crate::platform::SessionEvent::Locked);
    let _o = open_app(&mut t, "com.o", "o", "o");
    assert!(asking(&t).is_none(), "away");
}

// ---- size-limited windows in a tiled layout --------------------------------

/// The home Mac's left monitor: 1920x1080 at (-1920, 163).
fn zowie() -> MonitorInfo {
    MonitorInfo {
        uuid: "zowie".into(),
        name: "ZOWIE RL LCD (2)".into(),
        frame: r(-1920.0, 163.0, 1920.0, 1080.0),
        visible: r(-1920.0, 163.0, 1920.0, 1080.0),
        is_main: false,
        builtin: false,
    }
}

/// The home Mac's middle monitor: 2560x1440 at the origin.
fn cq32() -> MonitorInfo {
    MonitorInfo {
        uuid: "cq32".into(),
        name: "CQ32G4".into(),
        frame: r(0.0, 0.0, 2560.0, 1440.0),
        visible: r(0.0, 0.0, 2560.0, 1440.0),
        is_main: true,
        builtin: false,
    }
}

/// The shipped layout and gaps (`h_master`, 0.55, 8 inside and out),
/// windows tiled where they open.
fn cfg_shipped(layout: Layout) -> Config {
    let mut c = Config::default();
    c.layout.default = layout;
    c.workspaces.new_window = tatami_config::NewWindow::Tile;
    c.workspaces.one_window_each = tatami_config::OneWindowEach::Never;
    c
}

/// Tailscale's window: no narrower than 890, no larger than 1280x1024.
fn tailscale_limits() -> Behaviour {
    Behaviour {
        min_size: Some(Size { w: 890.0, h: 0.0 }),
        max_size: Some(Size {
            w: 1280.0,
            h: 1024.0,
        }),
        ..Behaviour::default()
    }
}

/// Podman Desktop (no narrower than 640) and Tailscale, Tailscale
/// opening at `tailscale`.
fn podman_and_tailscale(tailscale: Rect) -> (FakePlatform, Vec<WindowHandle>) {
    let f = FakePlatform::new(vec![zowie()]);
    let p = f.add_app("io.podmandesktop.PodmanDesktop", "Podman Desktop");
    let t = f.add_app("io.tailscale.ipn.macsys", "Tailscale");
    let pw = f.add_window(p, "Podman Desktop", r(-1912.0, 171.0, 1904.0, 1064.0));
    let tw = f.add_window(t, "", tailscale);
    f.set_behaviour(
        pw,
        Behaviour {
            min_size: Some(Size { w: 640.0, h: 0.0 }),
            ..Behaviour::default()
        },
    );
    f.set_behaviour(tw, tailscale_limits());
    f.take_events();
    (f, vec![pw, tw])
}

/// Ten minutes of a desk nobody touches: rescans, sweeps, every clock.
/// The frames asked for meanwhile.
fn quiet_ten_minutes(t: &mut T) -> Vec<Rect> {
    for _ in 0..200 {
        t.elapse(super::APP_SCAN_EVERY);
        t.settle();
    }
    t.calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::SetFrame { rect, .. } => Some(rect),
            _ => None,
        })
        .collect()
}

#[test]
fn two_size_limited_windows_fill_the_monitor_and_stay_put() {
    // Tailscale moved onto the left monitor beside Podman: a hole between
    // them, and every half minute the forgotten minimums were asked for
    // again, the windows refused, and both moved back and forth for good
    // with nobody touching anything.
    for layout in [Layout::HMaster, Layout::HTiles] {
        let (f, h) = podman_and_tailscale(r(-1300.0, 171.0, 1280.0, 1024.0));
        let mut t = start(f, cfg_shipped(layout), None);
        let (p, ts) = (t.frame(h[0]), t.frame(h[1]));
        assert!(p.w >= 640.0 && ts.w >= 890.0, "{layout:?}: {p:?} {ts:?}");
        // Gaps and both frames cover the width exactly: no hole, no
        // overlap.
        assert_eq!(p.x, -1912.0, "{layout:?}");
        assert_eq!(p.x + p.w + 8.0, ts.x, "{layout:?}: no hole, no overlap");
        assert_eq!(ts.x + ts.w, -8.0, "{layout:?}: to the right edge");
        assert_eq!((p.y, ts.y), (171.0, 171.0), "{layout:?}");
        assert!(ts.h <= 1024.0, "{layout:?}");
        let again = quiet_ten_minutes(&mut t);
        assert!(again.is_empty(), "{layout:?}: asked again {again:?}");
        assert_eq!((t.frame(h[0]), t.frame(h[1])), (p, ts), "{layout:?}");
    }
}

#[test]
fn the_home_macs_left_monitor_settles_where_it_should() {
    // The numbers from the log: master 0.55 of 1896 is 1043, which leaves
    // Tailscale 853; it takes no less than 890, so Podman gets 1006.
    let (f, h) = podman_and_tailscale(r(-1300.0, 171.0, 1280.0, 1024.0));
    let mut t = start(f, cfg_shipped(Layout::HMaster), None);
    assert_eq!(t.frame(h[0]), r(-1912.0, 171.0, 1006.0, 1064.0));
    assert_eq!(t.frame(h[1]), r(-898.0, 171.0, 890.0, 1024.0));
    assert!(quiet_ten_minutes(&mut t).is_empty());
}

#[test]
fn a_window_already_at_its_minimum_is_asked_once_more_then_left_alone() {
    // Tailscale opening at exactly 890: asked for 853 it does not move at
    // all, which an app still launching also does. Held for half a
    // minute, asked once more, refused the same way: kept for good.
    let (f, h) = podman_and_tailscale(r(-1300.0, 171.0, 890.0, 566.0));
    let mut t = start(f, cfg_shipped(Layout::HMaster), None);
    let settled = (t.frame(h[0]), t.frame(h[1]));
    assert_eq!(settled.1.w, 890.0);
    assert_eq!(settled.0.x + settled.0.w + 8.0, settled.1.x, "no hole");
    let again = quiet_ten_minutes(&mut t);
    let narrower = again
        .iter()
        .filter(|r| r.w < 890.0 && r.x > -1300.0)
        .count();
    assert!(narrower <= 1, "one more ask at most: {again:?}");
    // From then on nothing at all.
    assert!(quiet_ten_minutes(&mut t).is_empty());
    assert_eq!((t.frame(h[0]), t.frame(h[1])), settled);
}

#[test]
fn a_window_smaller_than_its_monitor_is_placed_once_and_never_asked_to_grow() {
    // Tailscale alone on the 2560x1440 monitor: asked for 2544x1424 it
    // stopped at 1280x1024. It sits in the corner of its slot and is not
    // asked to grow again.
    let f = FakePlatform::new(vec![cq32()]);
    let a = f.add_app("io.tailscale.ipn.macsys", "Tailscale");
    let tw = f.add_window(a, "", r(835.0, 227.0, 890.0, 566.0));
    f.set_behaviour(tw, tailscale_limits());
    f.take_events();
    let mut t = start_logged(f, cfg_shipped(Layout::HMaster), None);
    assert_eq!(t.frame(tw), r(8.0, 8.0, 1280.0, 1024.0));
    let first = set_frames(&t.calls(), tw).len();
    assert!((1..=3).contains(&first), "one transaction: {first} writes");
    let id = t.r.by_handle[&tw];
    assert_eq!(
        t.r.wins[id].w.max(),
        Some(Size {
            w: 1280.0,
            h: 1024.0
        }),
        "it grew on the write and stopped far short: a maximum"
    );
    assert!(quiet_ten_minutes(&mut t).is_empty());
    t.ok("balance-sizes");
    assert!(
        set_frames(&t.calls(), tw).is_empty(),
        "a layout asks nothing"
    );
}

#[test]
fn a_neighbour_takes_the_space_a_window_cannot_use() {
    // A window that stops at 800 wide in a 1264 slot left a hole beside
    // it; its neighbour takes the space instead.
    let f = FakePlatform::new(vec![cq32()]);
    let a = f.add_app("com.a", "a");
    let b = f.add_app("com.b", "b");
    let aw = f.add_window(a, "a", r(8.0, 8.0, 400.0, 400.0));
    let bw = f.add_window(b, "b", r(900.0, 8.0, 400.0, 400.0));
    f.set_behaviour(
        aw,
        Behaviour {
            max_size: Some(Size {
                w: 800.0,
                h: 2000.0,
            }),
            ..Behaviour::default()
        },
    );
    f.take_events();
    let mut t = start(f, cfg_shipped(Layout::HTiles), None);
    assert_eq!(t.frame(aw), r(8.0, 8.0, 800.0, 1424.0));
    assert_eq!(t.frame(bw), r(816.0, 8.0, 1736.0, 1424.0));
    assert!(quiet_ten_minutes(&mut t).is_empty());
}

#[test]
fn minimums_that_cannot_fit_overlap_at_fixed_places_and_stay_put() {
    // Two windows that will not go narrower than 1200 on a 1920 monitor:
    // they overlap, the first from the left edge, the last to the right
    // edge, and nothing moves after.
    for layout in [Layout::HMaster, Layout::HTiles] {
        let f = FakePlatform::new(vec![zowie()]);
        let a = f.add_app("com.a", "a");
        let b = f.add_app("com.b", "b");
        let aw = f.add_window(a, "a", r(-1912.0, 171.0, 1300.0, 1064.0));
        let bw = f.add_window(b, "b", r(-1300.0, 171.0, 1300.0, 1064.0));
        for w in [aw, bw] {
            f.set_behaviour(
                w,
                Behaviour {
                    min_size: Some(Size { w: 1200.0, h: 0.0 }),
                    ..Behaviour::default()
                },
            );
        }
        f.take_events();
        let mut t = start(f, cfg_shipped(layout), None);
        let (fa, fb) = (t.frame(aw), t.frame(bw));
        assert_eq!((fa.x, fa.w), (-1912.0, 1200.0), "{layout:?}");
        assert_eq!((fb.x + fb.w, fb.w), (-8.0, 1200.0), "{layout:?}");
        assert!(quiet_ten_minutes(&mut t).is_empty(), "{layout:?}");
        assert_eq!((t.frame(aw), t.frame(bw)), (fa, fb), "{layout:?}");
    }
}

// ---- move-node-to-own-workspace (alt+shift+w) ---------------------------------

/// Never hose the desk: every window is on exactly one live workspace,
/// a tile in exactly one tree and a float on exactly one list.
fn assert_each_window_once(t: &T) {
    for (id, m) in t.r.wins.iter() {
        let title = &m.w.title;
        assert!(
            t.r.workspaces.contains_key(m.ws) && t.r.model.name_of(m.ws).is_some(),
            "{title}: on no workspace"
        );
        let in_trees =
            t.r.workspaces
                .values()
                .filter(|w| {
                    t.r.tree
                        .leaves(w.root)
                        .into_iter()
                        .any(|l| t.r.tree.window_of(l) == Some(id))
                })
                .count();
        let in_floats =
            t.r.workspaces
                .values()
                .filter(|w| w.floating.contains(&id))
                .count();
        let want = match m.w.kind {
            _ if m.w.away() => (0, 0),
            WindowKind::Tiled | WindowKind::Fullscreen => (1, 0),
            WindowKind::Floating => (0, 1),
            _ => (0, 0),
        };
        assert_eq!((in_trees, in_floats), want, "{title}: {:?}", m.w.kind);
    }
}

/// `h` is on screen, not parked, and has the focus.
fn assert_shown_and_focused(t: &mut T, h: WindowHandle, mons: &[Rect]) {
    assert_eq!(t.focused(), Some(h), "focused");
    let f = t.frame(h);
    assert!(!is_parked(&f, mons), "parked at {f:?}");
}

fn alt_shift(code: u16) -> RawKeyEvent {
    down(
        code,
        Mods {
            alt: true,
            shift: true,
            ..Mods::default()
        },
    )
}

const K_O: u16 = 0x1F;

#[test]
fn alt_shift_w_puts_the_window_alone_on_a_workspace_named_after_its_app() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.chrome", "page", 400.0)],
    );
    t.focus(h[1]);
    let one = t.ws_of(h[0]);
    assert_eq!(t.ws_of(h[1]), one, "side by side to start with");
    let count = t.r.model.workspaces_on(t.mon_id("m1")).len();
    // The chord, as pressed.
    assert_eq!(t.key(alt_shift(K_W)), KeyDisposition::Swallow);
    t.drain();
    t.settle();
    let chrome = t.r.model.find("chrome").expect("named after the app");
    assert_eq!(t.r.ws_monitor(chrome), t.mon_id("m1"), "on its monitor");
    assert!(
        !t.r.model.is_kept(chrome),
        "not kept: it goes with the window"
    );
    assert_eq!(t.visible_name("m1"), "chrome", "shown at once");
    assert_eq!(t.tiles_in(chrome), [h[1]], "alone there");
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H), "full-size");
    assert_shown_and_focused(&mut t, h[1], &[r(0.0, 0.0, W, H)]);
    // The workspace it left keeps the other, laid out to the full width.
    assert_eq!(t.ws_of(h[0]), one);
    assert_eq!(t.tiles_in(one), [h[0]]);
    assert_eq!(
        t.r.model.workspaces_on(t.mon_id("m1")).len(),
        count + 1,
        "one workspace more, nothing else"
    );
    assert_each_window_once(&t);
    let name = t.r.ws_name(one).to_string();
    t.ok(&format!("workspace {name}"));
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "the other fills its own");
    assert_each_window_once(&t);
}

#[test]
fn own_workspace_is_made_on_the_windows_monitor_and_the_other_is_left_be() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.chrome", "page", 400.0),
            win("com.c", "c", W + 10.0),
        ],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[1]);
    let m2_shows = t.visible_name("m2");
    let c_frame = t.frame(h[2]);
    let resp = t.run("move-node-to-own-workspace");
    assert!(resp.ok, "{}", resp.error);
    let chrome = t.r.model.find("chrome").unwrap();
    assert_eq!(t.r.ws_monitor(chrome), t.mon_id("m1"));
    assert_eq!(t.visible_name("m1"), "chrome");
    assert_eq!(
        t.visible_name("m2"),
        m2_shows,
        "the other monitor unchanged"
    );
    assert_eq!(t.frame(h[2]), c_frame, "and its window unmoved");
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H));
    assert_shown_and_focused(&mut t, h[1], &[r(0.0, 0.0, W, H), r(W, 0.0, W, H)]);
    assert_each_window_once(&t);
}

#[test]
fn a_second_window_of_the_same_app_gets_app_2() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.chrome", "page", 300.0),
            win("com.chrome", "docs", 600.0),
        ],
    );
    let one = t.ws_of(h[0]);
    let name = t.r.ws_name(one).to_string();
    t.focus(h[1]);
    t.ok("move-node-to-own-workspace");
    assert_eq!(ws_name_of(&t, h[1]), "chrome");
    t.ok(&format!("workspace {name}"));
    t.focus(h[2]);
    t.ok("move-node-to-own-workspace");
    assert_eq!(ws_name_of(&t, h[2]), "chrome-2");
    assert_eq!(t.visible_name("m1"), "chrome-2");
    assert_eq!(t.tiles_in(one), [h[0]], "a is left alone on its own");
    assert_eq!(ws_name_of(&t, h[1]), "chrome", "the first stays put");
    assert_shown_and_focused(&mut t, h[2], &[r(0.0, 0.0, W, H)]);
    assert_each_window_once(&t);
}

#[test]
fn a_window_already_alone_stays_and_that_is_said() {
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.chrome", "page", 0.0)]);
    t.focus(h[0]);
    let ws = t.ws_of(h[0]);
    let names = |t: &T| -> Vec<String> {
        t.r.model
            .workspaces_on(t.mon_id("m1"))
            .into_iter()
            .map(|w| t.r.ws_name(w).to_string())
            .collect()
    };
    let before = names(&t);
    t.calls();
    let resp = t.run("move-node-to-own-workspace");
    assert!(resp.ok, "not an error: {}", resp.error);
    assert!(resp.stdout.contains("already alone"), "{}", resp.stdout);
    let flash = t.r.flash.as_ref().map(|f| f.0.clone()).unwrap_or_default();
    assert!(
        flash.contains("already alone"),
        "said in the status: {flash}"
    );
    assert_eq!(t.ws_of(h[0]), ws, "not moved");
    assert_eq!(names(&t), before, "no workspace made");
    assert!(
        !t.calls()
            .iter()
            .any(|c| matches!(c, FakeCall::SetFrame { .. })),
        "nothing moved on screen"
    );
    // A minimised neighbour does not count: it is out of sight.
    let b = open_app(&mut t, "com.b", "b", "b");
    t.fake().set_minimized(b, true).unwrap();
    t.settle();
    t.focus(h[0]);
    let resp = t.run("move-node-to-own-workspace");
    assert!(resp.stdout.contains("already alone"), "{}", resp.stdout);
    assert!(t.r.model.find("chrome").is_none());
    assert_each_window_once(&t);
}

#[test]
fn closing_the_moved_window_lets_its_workspace_go() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.chrome", "page", 400.0)],
    );
    let one = t.ws_of(h[0]);
    let name = t.r.ws_name(one).to_string();
    t.focus(h[1]);
    t.ok("move-node-to-own-workspace");
    assert!(t.r.model.find("chrome").is_some());
    t.fake().remove_window(h[1]);
    t.settle();
    assert!(t.r.model.find("chrome").is_none(), "not kept: it went");
    assert_eq!(t.visible_name("m1"), name, "back to the one before");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H));
    assert_shown_and_focused(&mut t, h[0], &[r(0.0, 0.0, W, H)]);
    assert_each_window_once(&t);
}

#[test]
fn a_float_is_tiled_on_the_way_and_a_fullscreen_tile_lands_as_a_tile() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[
            win("com.a", "a", 0.0),
            win("com.chrome", "page", 300.0),
            win("com.code", "src", 600.0),
        ],
    );
    t.focus(h[1]);
    t.ok("layout floating");
    let page = t.r.by_handle[&h[1]];
    assert_eq!(t.r.wins[page].w.kind, WindowKind::Floating);
    t.ok("move-node-to-own-workspace");
    let chrome = t.r.model.find("chrome").unwrap();
    // The point is the window seen whole: a float fills its new one.
    assert_eq!(t.r.wins[page].w.kind, WindowKind::Tiled);
    assert!(t.r.workspaces[chrome].floating.is_empty());
    assert_eq!(t.tiles_in(chrome), [h[1]]);
    assert_eq!(t.visible_name("m1"), "chrome");
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H), "full-size");
    assert_shown_and_focused(&mut t, h[1], &[r(0.0, 0.0, W, H)]);
    assert_each_window_once(&t);
    // Our fullscreen: the one tile of its new workspace.
    let one = t.ws_of(h[0]);
    let name = t.r.ws_name(one).to_string();
    t.ok(&format!("workspace {name}"));
    t.focus(h[2]);
    t.ok("fullscreen");
    t.ok("move-node-to-own-workspace");
    let code = t.r.model.find("code").unwrap();
    let src = t.r.by_handle[&h[2]];
    assert_eq!(t.r.wins[src].w.kind, WindowKind::Tiled);
    assert_eq!(t.tiles_in(code), [h[2]]);
    assert_eq!(t.frame(h[2]), r(0.0, 0.0, W, H));
    assert_shown_and_focused(&mut t, h[2], &[r(0.0, 0.0, W, H)]);
    assert_eq!(t.tiles_in(one), [h[0]]);
    assert_each_window_once(&t);
}

#[test]
fn a_float_already_alone_is_tiled_where_it_is() {
    let (mut t, h) = setup(vec![mon("m1", 0.0)], &[win("com.chrome", "page", 0.0)]);
    t.focus(h[0]);
    t.ok("layout floating");
    let ws = t.ws_of(h[0]);
    let n = t.r.workspaces.len();
    let resp = t.run("move-node-to-own-workspace");
    assert!(resp.ok && resp.stdout.contains("tiled"), "{resp:?}");
    let page = t.r.by_handle[&h[0]];
    assert_eq!(t.r.wins[page].w.kind, WindowKind::Tiled);
    assert_eq!(t.ws_of(h[0]), ws, "not moved");
    assert_eq!(t.r.workspaces.len(), n, "no workspace made");
    assert_eq!(t.frame(h[0]), r(0.0, 0.0, W, H), "fills its workspace");
    assert_shown_and_focused(&mut t, h[0], &[r(0.0, 0.0, W, H)]);
    assert_each_window_once(&t);
}

#[test]
fn an_empty_workspace_of_the_apps_name_is_used_as_own_workspace_uses_it() {
    // One rule with `new_window = "own-workspace"`: the `chrome` you made
    // (kept, empty) takes the window, wherever it is, and is shown there.
    let (mut t, h) = setup(
        vec![mon("m1", 0.0), mon("m2", W)],
        &[
            win("com.a", "a", 0.0),
            win("com.chrome", "page", 400.0),
            win("com.c", "c", W + 10.0),
        ],
    );
    let m2 = t.mon_id("m2");
    t.fake().set_mouse(tatami_protocol::Point {
        x: W + 100.0,
        y: 100.0,
    });
    t.ok("workspace-new chrome");
    let chrome = t.r.model.find("chrome").unwrap();
    assert_eq!(t.r.ws_monitor(chrome), m2);
    t.ok("workspace-back-and-forth");
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[1]);
    let one = t.ws_of(h[0]);
    t.ok("move-node-to-own-workspace");
    assert_eq!(t.ws_of(h[1]), chrome, "the empty chrome took it");
    assert!(t.r.model.find("chrome-2").is_none(), "no second one made");
    assert_eq!(t.visible_name("m2"), "chrome", "shown on its monitor");
    assert_eq!(t.r.ws_monitor(t.ws_of(h[0])), t.mon_id("m1"));
    assert_eq!(t.tiles_in(one), [h[0]]);
    assert_eq!(t.frame(h[1]), r(W, 0.0, W, H));
    assert_shown_and_focused(&mut t, h[1], &[r(0.0, 0.0, W, H), r(W, 0.0, W, H)]);
    assert_each_window_once(&t);
}

#[test]
fn a_failed_move_from_the_overview_leaves_no_workspace_behind() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.chrome", "page", 400.0)],
    );
    t.fake()
        .set_native_fullscreen(h[1], true, r(0.0, 0.0, W, H));
    t.settle();
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.ok("overview");
    let page = t.r.by_handle[&h[1]];
    let ws = t.r.wins[page].ws;
    // It will not leave fullscreen.
    t.fake().set_behaviour(
        h[1],
        Behaviour {
            invalid: 1,
            ..Behaviour::default()
        },
    );
    let n = t.r.workspaces.len();
    // What ctrl+o runs for the highlighted window (the overview does not
    // list a window on a fullscreen Space of its own).
    let err = t.r.move_to_own_ws(page, false).unwrap_err();
    assert!(err.contains("fullscreen"), "said: {err}");
    assert!(t.r.model.find("chrome").is_none(), "nothing left behind");
    assert_eq!(t.r.workspaces.len(), n);
    assert_eq!(t.r.wins[page].ws, ws, "still where it was");
    assert!(t.r.overview, "the list stays");
    assert_each_window_once(&t);
}

#[test]
fn a_native_fullscreen_window_is_asked_out_and_lands_alone() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.chrome", "page", 400.0)],
    );
    t.fake()
        .set_native_fullscreen(h[1], true, r(0.0, 0.0, W, H));
    t.settle();
    t.focus(h[1]);
    t.calls();
    t.ok("move-node-to-own-workspace");
    assert!(t.calls().contains(&FakeCall::SetFullscreen(h[1], false)));
    t.settle();
    let chrome = t.r.model.find("chrome").unwrap();
    let page = t.r.by_handle[&h[1]];
    assert_eq!(t.r.wins[page].w.kind, WindowKind::Tiled);
    assert_eq!(t.tiles_in(chrome), [h[1]]);
    assert_eq!(t.visible_name("m1"), "chrome");
    assert_eq!(t.frame(h[1]), r(0.0, 0.0, W, H));
    assert_shown_and_focused(&mut t, h[1], &[r(0.0, 0.0, W, H)]);
    assert_each_window_once(&t);
}

#[test]
fn a_minimised_window_or_no_focus_moves_nothing() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.chrome", "page", 400.0)],
    );
    t.fake().set_minimized(h[1], true).unwrap();
    t.settle();
    let page = t.r.by_handle[&h[1]];
    let ws = t.r.wins[page].ws;
    // Focus never rests on a minimised window; asked all the same, it is
    // refused rather than given a tile.
    let err = t.r.move_to_own_ws(page, true).unwrap_err();
    assert!(err.contains("minimised"), "{err}");
    assert_eq!(t.r.wins[page].ws, ws);
    assert!(t.r.wins[page].leaf.is_none());
    assert!(t.r.model.find("chrome").is_none());
    // No focused window: nothing happens.
    t.r.focused = None;
    let resp = t.run("move-node-to-own-workspace");
    assert!(
        !resp.ok && resp.error.contains("no focused window"),
        "{resp:?}"
    );
    assert!(t.r.model.find("chrome").is_none());
    assert_each_window_once(&t);
}

#[test]
fn ctrl_o_on_the_overview_sends_the_highlighted_window_to_its_own() {
    let (mut t, h) = setup(
        vec![mon("m1", 0.0)],
        &[win("com.a", "a", 0.0), win("com.chrome", "page", 400.0)],
    );
    t.fake()
        .set_mouse(tatami_protocol::Point { x: 100.0, y: 100.0 });
    t.focus(h[0]);
    t.ok("overview");
    let page = t.r.by_handle[&h[1]];
    t.r.overview_sel =
        t.r.overview_items
            .iter()
            .position(|&i| i == OverviewItem::Window(page))
            .expect("listed");
    assert_eq!(t.key(down(K_O, ctrl())), KeyDisposition::Swallow);
    t.settle();
    let chrome = t.r.model.find("chrome").expect("made");
    assert_eq!(t.r.wins[page].ws, chrome);
    assert_eq!(t.tiles_in(chrome), [h[1]]);
    assert!(t.r.overview, "the list stays");
    assert_eq!(
        t.r.overview_items.get(t.r.overview_sel),
        Some(&OverviewItem::Window(page)),
        "the highlight follows the window"
    );
    assert_each_window_once(&t);
    // Not on a window: said, nothing made.
    t.r.overview_sel = 0;
    let n = t.r.workspaces.len();
    t.key(down(K_O, ctrl()));
    assert_eq!(t.r.workspaces.len(), n);
    let flash = t.r.flash.as_ref().map(|f| f.0.clone()).unwrap_or_default();
    assert!(flash.contains("highlight a window"), "{flash}");
}
