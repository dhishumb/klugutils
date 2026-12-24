//! `earwig drive SCRIPT --out DIR` (hidden; release checks): the real
//! window (eframe's own event loop and GPU drawing, the real listener
//! scan, real programs) driven by a script, step by step.
//!
//! - Input goes into the window's own event queue (`raw_input_hook`):
//!   pointer moves, presses and releases at a widget's place, keys and
//!   typed text. No synthetic OS input, so no Accessibility or Screen
//!   Recording permission; the window is not activated (it does not take
//!   the keyboard from the app in front).
//! - Widgets are found by the labels egui gives them (its AccessKit
//!   tree, read in an output hook), as the headless tests find them.
//! - Pictures are the window's own frames (egui's screenshot command),
//!   written as PNG; nothing reads the screen.
//! - On macOS each `hit` step asks AppKit which view a real click at a
//!   widget's centre would reach: the drawing view, or something on top
//!   of it (the title bar). Injected input cannot tell; this can.
//! - Every step is logged as PASS or FAIL in `DIR/drive.log`; the first
//!   FAIL ends the run. The window closes at the end, which stops every
//!   program it started; programs the script spawned itself are ended
//!   too. Exit code 0 only when every step passed.
//!
//! Only honoured with `KLUG_SCRATCH=1` and a scratch `EARWIG_STATE_DIR`
//! (never earwig's real folder): it starts programs and writes settings.
//!
//! The script: one step per line, `#` starts a comment.
//!
//! ```text
//! launch FOLDER COMMAND      the Run box's Run in FOLDER
//! spawn FOLDER COMMAND       start a program outside earwig (own job)
//! type TEXT                  type it, one key a frame (keys: xx, J, gt, p)
//! key Enter|Escape|Tab       press a key
//! cmd LINE                   run a `:` command line
//! click LABEL                click the widget labelled LABEL
//! click~ TEXT                click the first widget whose label has TEXT
//! click-card TITLE           click the listener card of TITLE
//! click-tab N                click session tab N (0 first)
//! hit-tab N                  AppKit: a click on session tab N reaches the view
//! hit LABEL                  the same for a widget
//! geometry                   AppKit: the drawing fits the window's content
//! call N PATH                GET PATH from session N's server
//! wait SECS COND             wait until COND (fails after SECS)
//! expect COND                COND within 2 s (a few frames)
//! shot NAME                  the window's frame as DIR/NAME.png
//! sleep SECS
//! quit                       close the window as q does
//! ```
//!
//! Conditions: `sessions=N`, `active=N`, `view=Overview`, `bars=hidden`,
//! `launched=N`, `server=N` (session N's Overview is about a process
//! under the one it started), `helpers=N` (its Python agent and
//! interposer report), `title-is-server=N`, `marked=N` (the list marks
//! session N's server open), `running-all`, `profiled=N` (a call of
//! session N has a This call profile), `rows=N:M` (session N has M Traffic
//! rows), `pane=Profile` (the open row's pane), `calltab=Path` (its This
//! call sub-tab), `help=open|closed`, `cmdline=…`, `settings=…`,
//! `dialog=…` (the shown session's restart or capture dialog), `label~TEXT`, `nolabel~TEXT`, `message~TEXT`. In arguments
//! and conditions, `{serverN}` is session N's server pid, `{pidN}` its
//! own and `{portN}` the server's first port.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect};

use super::{EarwigApp, Start};

/// The longest a whole run may take.
const RUN_LIMIT: Duration = Duration::from_secs(600);
/// How long a widget is looked for before a click fails.
const FIND_FOR: Duration = Duration::from_secs(8);
/// How long `expect` gives the window to show what the last step did.
const EXPECT_WITHIN: f64 = 2.0;

/// One step of a script.
#[derive(Clone, Debug)]
enum Step {
    Launch(String, String),
    Spawn(String, String),
    Type(String),
    Key(Key),
    Cmd(String),
    Click(String),
    ClickPart(String),
    ClickCard(String),
    ClickTab(usize),
    HitTab(usize),
    Hit(String),
    Geometry,
    Call(usize, String),
    Wait(f64, String),
    Shot(String),
    Sleep(f64),
    Quit,
}

/// Read a script: the steps, or the first line that is not one.
fn parse(text: &str) -> Result<Vec<(usize, String, Step)>, String> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        let two = || -> Result<(String, String), String> {
            rest.split_once(' ')
                .map(|(a, b)| (a.to_string(), b.trim().to_string()))
                .ok_or_else(|| format!("line {}: {word} needs two arguments", i + 1))
        };
        let num = |s: &str| -> Result<usize, String> {
            s.parse()
                .map_err(|_| format!("line {}: {s:?} is not a number", i + 1))
        };
        let secs = |s: &str| -> Result<f64, String> {
            s.parse()
                .map_err(|_| format!("line {}: {s:?} is not seconds", i + 1))
        };
        let step = match word {
            "launch" => {
                let (a, b) = two()?;
                Step::Launch(a, b)
            }
            "spawn" => {
                let (a, b) = two()?;
                Step::Spawn(a, b)
            }
            "type" => Step::Type(rest.to_string()),
            "key" => Step::Key(match rest {
                "Enter" => Key::Enter,
                "Escape" => Key::Escape,
                "Tab" => Key::Tab,
                other => return Err(format!("line {}: no key {other:?}", i + 1)),
            }),
            "cmd" => Step::Cmd(rest.to_string()),
            "click" => Step::Click(rest.to_string()),
            "click~" => Step::ClickPart(rest.to_string()),
            "click-card" => Step::ClickCard(rest.to_string()),
            "click-tab" => Step::ClickTab(num(rest)?),
            "hit-tab" => Step::HitTab(num(rest)?),
            "hit" => Step::Hit(rest.to_string()),
            "geometry" => Step::Geometry,
            "call" => {
                let (a, b) = two()?;
                Step::Call(num(&a)?, b)
            }
            "wait" => {
                let (a, b) = two()?;
                Step::Wait(secs(&a)?, b)
            }
            // A few frames for what the last step did to show.
            "expect" => Step::Wait(EXPECT_WITHIN, rest.to_string()),
            "shot" => Step::Shot(rest.to_string()),
            "sleep" => Step::Sleep(secs(rest)?),
            "quit" => Step::Quit,
            other => return Err(format!("line {}: no step {other:?}", i + 1)),
        };
        out.push((i + 1, line.to_string(), step));
    }
    Ok(out)
}

/// Why the drive mode refuses to run here, if it does: it starts
/// programs and writes settings, so only in scratch state.
pub fn refusal() -> Option<String> {
    if std::env::var("KLUG_SCRATCH").as_deref() != Ok("1") {
        return Some("earwig drive runs only with KLUG_SCRATCH=1 (scratch state)".into());
    }
    let Some(dir) = std::env::var_os("EARWIG_STATE_DIR").filter(|d| !d.is_empty()) else {
        return Some("earwig drive needs a scratch EARWIG_STATE_DIR".into());
    };
    let dir = PathBuf::from(dir);
    let real: Vec<PathBuf> = [
        std::env::var_os("KLUG_HOME").map(|k| PathBuf::from(k).join("data/earwig")),
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".klugutils/data/earwig")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if real.contains(&dir) {
        return Some(format!(
            "EARWIG_STATE_DIR {} is earwig's own folder; earwig drive needs a scratch one",
            dir.display()
        ));
    }
    None
}

/// A widget egui described this frame.
#[derive(Clone, Debug)]
struct Node {
    label: String,
    role: Role,
    rect: Rect,
}

/// Reads egui's AccessKit tree at the end of each frame.
struct NodeTap(Arc<Mutex<Vec<Node>>>);

impl egui::Plugin for NodeTap {
    fn debug_name(&self) -> &'static str {
        "earwig-drive-nodes"
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        let Some(u) = &output.platform_output.accesskit_update else {
            return;
        };
        let nodes: Vec<Node> = u
            .nodes
            .iter()
            .filter_map(|(_, n)| {
                let b = n.bounds()?;
                Some(Node {
                    // egui gives a plain label its text as the value.
                    label: n.label().or(n.value()).unwrap_or_default().to_string(),
                    role: n.role(),
                    rect: Rect::from_min_max(
                        Pos2::new(b.x0 as f32, b.y0 as f32),
                        Pos2::new(b.x1 as f32, b.y1 as f32),
                    ),
                })
            })
            .collect();
        if let Ok(mut g) = self.0.lock() {
            *g = nodes;
        }
    }
}

/// Where the current step is.
#[derive(Default)]
struct Phase {
    /// Frames spent on it.
    frames: u32,
    /// The click's place, once found.
    at: Option<Pos2>,
    /// Characters typed so far.
    typed: usize,
    /// The picture asked for.
    shot_asked: bool,
}

struct Driver {
    app: EarwigApp,
    steps: Vec<(usize, String, Step)>,
    at: usize,
    phase: Phase,
    began: Instant,
    step_began: Instant,
    nodes: Arc<Mutex<Vec<Node>>>,
    /// Events for the next frame.
    inject: Vec<Event>,
    out: PathBuf,
    log: std::fs::File,
    failed: Arc<Mutex<Option<String>>>,
    /// A picture that arrived, waiting to be written.
    picture: Option<Arc<egui::ColorImage>>,
    /// Programs `spawn` started (ended when the run ends).
    spawned: Vec<std::process::Child>,
    /// A step failed at this time: a picture, then the end.
    failing: Option<Instant>,
    done: bool,
}

impl Driver {
    fn say(&mut self, line: &str) {
        let _ = writeln!(self.log, "{line}");
        eprintln!("earwig drive: {line}");
    }

    fn fail(&mut self, why: String) {
        let (n, text, _) = self.steps[self.at].clone();
        let line = format!("FAIL line {n}: {text}: {why}");
        self.say(&line);
        if let Ok(mut f) = self.failed.lock() {
            *f = Some(line);
        }
        // A picture of the window first (`tick`), then the end.
        self.failing = Some(Instant::now());
        self.phase = Phase::default();
        self.picture = None;
    }

    fn pass(&mut self, note: &str) {
        let (n, text, _) = self.steps[self.at].clone();
        let took = self.step_began.elapsed().as_millis();
        let note = if note.is_empty() {
            String::new()
        } else {
            format!(" ({note})")
        };
        self.say(&format!("PASS line {n}: {text}{note} [{took} ms]"));
        self.at += 1;
        self.phase = Phase::default();
        self.step_began = Instant::now();
        if self.at >= self.steps.len() {
            self.say("all steps passed");
            self.finish();
        }
    }

    /// End the run: the window closes (its programs stop with it).
    fn finish(&mut self) {
        self.done = true;
        for c in &mut self.spawned {
            // Its whole job (`spawn` starts one): a launcher's children too.
            if let Ok(pgid) = i32::try_from(c.id()) {
                // SAFETY: a signal to the job this run started.
                unsafe { libc::kill(-pgid, libc::SIGKILL) };
            }
            let _ = c.kill();
            let _ = c.wait();
        }
        self.spawned.clear();
    }

    fn nodes(&self) -> Vec<Node> {
        self.nodes.lock().map(|g| g.clone()).unwrap_or_default()
    }

    /// `{server0}`, `{pid0}`, `{port0}` in `s`, filled in.
    fn fill(&self, s: &str) -> String {
        let mut out = s.to_string();
        for (i, v) in self.app.sessions.iter().enumerate() {
            out = out
                .replace(&format!("{{server{i}}}"), &server_pid(v).to_string())
                .replace(&format!("{{pid{i}}}"), &v.session().pid().to_string());
            if let Some(p) = server_port(v) {
                out = out.replace(&format!("{{port{i}}}"), &p.to_string());
            }
        }
        out
    }

    /// Whether `cond` holds now; `Err` when it cannot be read.
    fn holds(&self, cond: &str) -> Result<bool, String> {
        let app = &self.app;
        let session = |i: &str| -> Result<&earwig_ui::SessionView, String> {
            let i: usize = i.parse().map_err(|_| format!("{i:?} is not a session"))?;
            app.sessions
                .get(i)
                .ok_or_else(|| format!("no session {i} ({} open)", app.sessions.len()))
        };
        if let Some(t) = cond.strip_prefix("label~") {
            return Ok(self.nodes().iter().any(|n| n.label.contains(t)));
        }
        if let Some(t) = cond.strip_prefix("nolabel~") {
            return Ok(!self.nodes().iter().any(|n| n.label.contains(t)));
        }
        if let Some(t) = cond.strip_prefix("message~") {
            return Ok(app.message.as_ref().is_some_and(|m| m.1.contains(t)));
        }
        if cond == "running-all" {
            return Ok(app.sessions.iter().all(|s| s.is_running()));
        }
        let (k, v) = cond
            .split_once('=')
            .ok_or_else(|| format!("no condition {cond:?}"))?;
        Ok(match k {
            "sessions" => app.sessions.len().to_string() == v,
            "active" => app.active.to_string() == v,
            "view" => app
                .sessions
                .get(app.active)
                .is_some_and(|s| s.tab_name() == v),
            "bars" => {
                (if app.conf.cfg.hide_bars {
                    "hidden"
                } else {
                    "shown"
                }) == v
            }
            "launched" => session(v)?.session().info().launched,
            "server" => {
                let s = session(v)?;
                server_pid(s) != s.session().pid()
            }
            "helpers" => session(v)?
                .in_process()
                .is_some_and(|s| s.python.active() && s.traffic.active()),
            "title-is-server" => {
                let s = session(v)?;
                s.title().ends_with(&format!("({})", server_pid(s)))
            }
            "marked" => app.picker.open_marker(server_pid(session(v)?)).is_some(),
            "profiled" => {
                let s = session(v)?;
                s.session()
                    .flows(&Default::default())
                    .iter()
                    .any(|f| s.call_pane(f).profiled())
            }
            "help" | "cmdline" | "settings" | "dialog" => {
                let open = match k {
                    "help" => app.help.is_some(),
                    "cmdline" => app.cmdline.is_some(),
                    "settings" => app.settings.is_some(),
                    _ => app
                        .sessions
                        .get(app.active)
                        .is_some_and(|s| s.dialog_open()),
                };
                (if open { "open" } else { "closed" }) == v
            }
            "pane" => app
                .sessions
                .get(app.active)
                .is_some_and(|s| format!("{:?}", s.detail_tab()) == v),
            "calltab" => app
                .sessions
                .get(app.active)
                .is_some_and(|s| format!("{:?}", s.call_tab()) == v),
            "rows" => {
                let (i, m) = v.split_once(':').ok_or_else(|| "rows=N:M".to_string())?;
                session(i)?.traffic_table().len().to_string() == m
            }
            other => return Err(format!("no condition {other:?}")),
        })
    }

    /// The step's widget: its centre, when shown.
    fn find(&self, step: &Step) -> Option<Pos2> {
        let nodes = self.nodes();
        let pick = |f: &dyn Fn(&Node) -> bool| nodes.iter().find(|n| f(n)).map(|n| n.rect.center());
        match step {
            Step::Click(l) | Step::Hit(l) => {
                let l = self.fill(l);
                pick(&|n| n.label == l)
            }
            Step::ClickPart(t) => {
                let t = self.fill(t);
                pick(&|n| n.label.contains(&t))
            }
            Step::ClickCard(title) => pick(&|n| {
                n.role == Role::Button
                    && n.label.starts_with(title.as_str())
                    && n.label.contains(" :")
            }),
            Step::ClickTab(i) | Step::HitTab(i) => {
                let title = self.app.sessions.get(*i)?.title().to_string();
                pick(&|n| n.role == Role::Button && n.label.starts_with(&title))
            }
            _ => None,
        }
    }

    /// Run the current step for this frame.
    fn tick(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.done {
            return;
        }
        if let Some(since) = self.failing {
            // The window as the failed step left it, then the end.
            if let Some(img) = self.picture.take() {
                let n = self.steps[self.at].0;
                let p = self.out.join(format!("FAIL-line-{n}.png"));
                match write_png(&p, &img) {
                    Ok(()) => self.say(&format!("the window then: {}", p.display())),
                    Err(e) => self.say(&format!("{}: {e}", p.display())),
                }
                self.finish();
            } else if !self.phase.shot_asked {
                self.phase.shot_asked = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            } else if since.elapsed() > Duration::from_secs(5) {
                self.finish();
            }
            return;
        }
        if self.began.elapsed() > RUN_LIMIT {
            self.fail(format!("the run took over {} s", RUN_LIMIT.as_secs()));
            return;
        }
        let step = self.steps[self.at].2.clone();
        self.phase.frames += 1;
        match step {
            Step::Launch(folder, line) => {
                self.app.launch(&folder, &line);
                match self.app.error.clone() {
                    Some(e) => self.fail(e),
                    None => self.pass(""),
                }
            }
            Step::Spawn(folder, line) => match spawn(&folder, &line) {
                Ok(c) => {
                    let pid = c.id();
                    self.spawned.push(c);
                    self.pass(&format!("pid {pid}"));
                }
                Err(e) => self.fail(e),
            },
            Step::Type(text) => {
                let chars: Vec<char> = text.chars().collect();
                // One key a frame, as a person types; then a frame for
                // the last one to act.
                match chars.get(self.phase.typed) {
                    Some(c) => {
                        self.inject.push(Event::Text(c.to_string()));
                        self.phase.typed += 1;
                    }
                    None if self.phase.frames > chars.len() as u32 + 1 => self.pass(""),
                    None => {}
                }
            }
            Step::Key(k) => match self.phase.frames {
                1 => self.inject.push(key(k, true)),
                2 => self.inject.push(key(k, false)),
                _ => self.pass(""),
            },
            Step::Cmd(line) => {
                let line = self.fill(&line);
                self.app.run_command(&line, ctx);
                self.pass("");
            }
            Step::Click(_) | Step::ClickPart(_) | Step::ClickCard(_) | Step::ClickTab(_) => {
                if self.phase.at.is_none() {
                    match self.find(&step) {
                        Some(p) => {
                            self.phase.at = Some(p);
                            self.phase.frames = 1;
                        }
                        None if self.step_began.elapsed() > FIND_FOR => {
                            self.fail("no such widget shown".into());
                            return;
                        }
                        None => return,
                    }
                }
                let p = self.phase.at.unwrap_or_default();
                match self.phase.frames {
                    1 => self.inject.push(Event::PointerMoved(p)),
                    2 => self.inject.push(button(p, true)),
                    3 => self.inject.push(button(p, false)),
                    4 => {}
                    _ => self.pass(&format!("at {:.0},{:.0}", p.x, p.y)),
                }
            }
            Step::HitTab(_) | Step::Hit(_) => match self.find(&step) {
                Some(p) => match super::titlebar::hit(frame, p) {
                    Some((true, what)) => self.pass(&format!("reaches {what}")),
                    Some((false, what)) => self.fail(format!(
                        "a click there reaches {what}, not the window's drawing"
                    )),
                    None => self.pass("no AppKit window here: not checked"),
                },
                None if self.step_began.elapsed() > FIND_FOR => {
                    self.fail("no such widget shown".into())
                }
                None => {}
            },
            Step::Geometry => {
                let egui_rect = ctx.content_rect();
                match super::titlebar::geometry(frame) {
                    Some(g) => {
                        let note = format!(
                            "egui {:.0}x{:.0}, view {:.0}x{:.0}, under the title bar {:.0}",
                            egui_rect.width(),
                            egui_rect.height(),
                            g.view_w,
                            g.view_h,
                            g.covered_top
                        );
                        let same = (egui_rect.width() - g.view_w as f32).abs() < 1.5
                            && (egui_rect.height() - g.view_h as f32).abs() < 1.5;
                        let bars = !self.app.conf.cfg.hide_bars;
                        if !same {
                            self.fail(format!("egui draws a different size than its view: {note}"));
                        } else if bars && g.covered_top > 0.5 {
                            self.fail(format!("the title bar covers the drawing: {note}"));
                        } else {
                            self.pass(&note);
                        }
                    }
                    None => self.pass("no AppKit window here: not checked"),
                }
            }
            Step::Call(i, path) => {
                let Some(port) = self.app.sessions.get(i).and_then(server_port) else {
                    self.fail(format!("session {i} has no server port"));
                    return;
                };
                match get(port, &path) {
                    Ok(()) => self.pass(&format!(":{port}")),
                    Err(e) => self.fail(e),
                }
            }
            Step::Wait(secs, cond) => match self.holds(&self.fill(&cond)) {
                Ok(true) => self.pass(""),
                Ok(false) if self.step_began.elapsed().as_secs_f64() >= secs => {
                    self.fail(format!("not so after {secs} s"))
                }
                Ok(false) => {}
                Err(e) => self.fail(e),
            },
            Step::Shot(name) => {
                if let Some(img) = self.picture.take() {
                    let p = self.out.join(format!("{name}.png"));
                    match write_png(&p, &img) {
                        Ok(()) => self.pass(&p.display().to_string()),
                        Err(e) => self.fail(format!("{}: {e}", p.display())),
                    }
                } else if !self.phase.shot_asked {
                    self.phase.shot_asked = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                        egui::UserData::default(),
                    ));
                } else if self.step_began.elapsed() > Duration::from_secs(10) {
                    self.fail("no frame came back".into());
                }
            }
            Step::Sleep(secs) => {
                if self.step_began.elapsed().as_secs_f64() >= secs {
                    self.pass("");
                }
            }
            Step::Quit => {
                self.app.quitting = true;
                self.pass("");
            }
        }
    }
}

fn key(k: Key, pressed: bool) -> Event {
    Event::Key {
        key: k,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn button(p: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// The process a session's Overview describes.
fn server_pid(v: &earwig_ui::SessionView) -> u32 {
    v.session().app_pid()
}

/// The first port the session's Overview lists.
fn server_port(v: &earwig_ui::SessionView) -> Option<u16> {
    v.session()
        .overview()
        .and_then(|o| o.network.listening.first().map(|l| l.port))
}

/// Start `line` (its words read as the Run box reads them; no leading
/// `NAME=value`) in `folder` with this process's environment, in a job
/// of its own (as a terminal starts it), output discarded.
fn spawn(folder: &str, line: &str) -> Result<std::process::Child, String> {
    use std::os::unix::process::CommandExt;
    let plan = earwig_core::start::plan(Path::new(folder), line, std::env::vars().collect())?;
    if !plan.lead.is_empty() {
        return Err("spawn takes no NAME=value in front".into());
    }
    std::process::Command::new(&plan.program)
        .args(&plan.args)
        .current_dir(&plan.folder)
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", plan.program.display()))
}

/// `GET path` on 127.0.0.1:`port`, answered 200.
fn get(port: u16, path: &str) -> Result<(), String> {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port))
        .map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    if out.starts_with("HTTP/1.") && out.contains(" 200 ") {
        Ok(())
    } else {
        Err(format!(
            "GET {path} answered {:?}",
            out.lines().next().unwrap_or("")
        ))
    }
}

/// An RGBA picture as a PNG (no compression: stored deflate blocks).
fn write_png(path: &Path, img: &egui::ColorImage) -> std::io::Result<()> {
    let [w, h] = img.size;
    let mut raw = Vec::with_capacity((w * 4 + 1) * h);
    for row in img.pixels.chunks(w) {
        raw.push(0);
        for c in row {
            raw.extend_from_slice(&c.to_srgba_unmultiplied());
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65_535).peekable();
    if chunks.peek().is_none() {
        z.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(c) = chunks.next() {
        z.push(u8::from(chunks.peek().is_none()));
        let n = c.len() as u16;
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(!n).to_le_bytes());
        z.extend_from_slice(c);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(&b"IHDR"[..], &ihdr[..]), (b"IDAT", &z[..]), (b"IEND", &[])] {
        png.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        png.extend_from_slice(&body);
        png.extend_from_slice(&crc32(&body).to_be_bytes());
    }
    std::fs::write(path, png)
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &x in data {
        c ^= u32::from(x);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

impl eframe::App for Driver {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        for e in &raw.events {
            if let Event::Screenshot { image, .. } = e {
                self.picture = Some(Arc::clone(image));
            }
        }
        raw.events.append(&mut self.inject);
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        eframe::App::logic(&mut self.app, ctx, frame);
    }

    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut self.app, root, frame);
        let ctx = root.ctx().clone();
        self.tick(&ctx, frame);
        if self.done {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.app.quitting && self.failing.is_none() {
            // `q` closes the window: right only as the script's last step.
            if self.at + 1 >= self.steps.len() {
                self.pass("the window closes");
            } else {
                self.fail("the window closed before the script's end".into());
            }
        }
        ctx.request_repaint();
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        // Closed by someone else (its close button, the system) before
        // the script's end: not a pass.
        let open = self.failed.lock().map(|f| f.is_none()).unwrap_or(false);
        if open && self.at < self.steps.len() {
            let n = self.steps[self.at].0;
            let line = format!("FAIL line {n}: the window closed before the script's end");
            self.say(&line);
            if let Ok(mut f) = self.failed.lock() {
                *f = Some(line);
            }
        }
        self.finish();
        eframe::App::on_exit(&mut self.app, gl);
    }
}

/// winit activates the app at launch (taking the keyboard from the app
/// in front) unless told not to.
#[cfg(target_os = "macos")]
fn not_activated() -> Option<eframe::EventLoopBuilderHook> {
    use winit::platform::macos::EventLoopBuilderExtMacOS;
    Some(Box::new(|b| {
        b.with_activate_ignoring_other_apps(false);
    }))
}

#[cfg(not(target_os = "macos"))]
fn not_activated() -> Option<eframe::EventLoopBuilderHook> {
    None
}

/// Run `script` in a real window; pictures and `drive.log` go to `out`.
/// The exit code: 0 when every step passed.
pub fn run(script: &Path, out: &Path) -> i32 {
    if let Some(why) = refusal() {
        eprintln!("earwig: {why}; nothing was started");
        return 2;
    }
    let text = match std::fs::read_to_string(script) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("earwig drive: {}: {e}", script.display());
            return 2;
        }
    };
    let steps = match parse(&text) {
        Ok(s) if !s.is_empty() => s,
        Ok(_) => {
            eprintln!("earwig drive: {}: no steps", script.display());
            return 2;
        }
        Err(e) => {
            eprintln!("earwig drive: {}: {e}", script.display());
            return 2;
        }
    };
    if let Err(e) = std::fs::create_dir_all(out) {
        eprintln!("earwig drive: {}: {e}", out.display());
        return 2;
    }
    let log = match std::fs::File::create(out.join("drive.log")) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("earwig drive: {}: {e}", out.display());
            return 2;
        }
    };
    let failed: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let finished = Arc::new(Mutex::new(false));
    let viewport = egui::ViewportBuilder::default()
        .with_title("earwig (drive)")
        .with_app_id("earwig-drive")
        .with_inner_size([1400.0, 900.0])
        // Not made the key window: the keyboard stays with the app in
        // front; the steps' input goes into this window's own queue.
        .with_active(false);
    let options = eframe::NativeOptions {
        viewport,
        event_loop_builder: not_activated(),
        ..Default::default()
    };
    let out = out.to_path_buf();
    let f2 = Arc::clone(&failed);
    let fin = Arc::clone(&finished);
    let r = eframe::run_native(
        "earwig-drive",
        options,
        Box::new(move |cc| {
            let mut app = EarwigApp::new(&cc.egui_ctx, Start::Empty);
            app.helpers_dir = Some(earwig_core::proxy::shared::state_dir().join("helpers"));
            let nodes = Arc::new(Mutex::new(Vec::new()));
            cc.egui_ctx.enable_accesskit();
            cc.egui_ctx.add_plugin(NodeTap(Arc::clone(&nodes)));
            *fin.lock().unwrap_or_else(|e| e.into_inner()) = true;
            let mut d = Driver {
                app,
                steps,
                at: 0,
                phase: Phase::default(),
                began: Instant::now(),
                step_began: Instant::now(),
                nodes,
                inject: Vec::new(),
                out,
                log,
                failed: f2,
                picture: None,
                spawned: Vec::new(),
                failing: None,
                done: false,
            };
            d.say(&format!(
                "window open (pid {}); {} steps",
                std::process::id(),
                d.steps.len()
            ));
            Ok(Box::new(d))
        }),
    );
    if let Err(e) = r {
        eprintln!("earwig drive: the window failed: {e}");
        return 1;
    }
    if !*finished.lock().unwrap_or_else(|e| e.into_inner()) {
        eprintln!("earwig drive: the window never opened");
        return 1;
    }
    match failed.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(line) => {
            eprintln!("earwig drive: {line}");
            1
        }
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_parse_and_bad_lines_say_where() {
        let s = parse(
            "# c\nlaunch ~/p 'py' wrap.py server.py\ntype xx\nwait 5 sessions=1\nexpect view=Overview\nclick-tab 1\nshot a\nquit\n",
        )
        .unwrap();
        assert_eq!(s.len(), 7);
        assert!(
            matches!(&s[0].2, Step::Launch(f, c) if f == "~/p" && c == "'py' wrap.py server.py")
        );
        assert!(matches!(&s[3].2, Step::Wait(x, c) if *x == EXPECT_WITHIN && c == "view=Overview"));
        assert!(parse("bogus x").unwrap_err().contains("line 1"));
        assert!(
            parse("wait x sessions=1")
                .unwrap_err()
                .contains("not seconds")
        );
    }

    #[test]
    fn pictures_are_valid_png() {
        let img = egui::ColorImage::new([3, 2], vec![egui::Color32::RED; 6]);
        let p = std::env::temp_dir().join(format!("earwig-drive-{}.png", std::process::id()));
        write_png(&p, &img).unwrap();
        let b = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        assert!(b.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }
}
