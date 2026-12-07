//! PROBE (not a gate): the Editor's scrolling, key to frame, through the
//! daemon's whole path - `App::handle_event`, `poll_async`, `App::render`
//! into a `Terminal<NormalizingBackend<WireBackend>>` (ratatui's diff and
//! the cell encode), the bincode frame, a Unix socket with a reader thread
//! decoding on the far side (the client's socket read), the
//! client's screen mirror and its blit into a crossterm backend writing
//! escape sequences. One `App` per file at 200x50, chat collapsed (the
//! default), no index job and no LSP unless the PATH has one.
//!
//! Run alone, in release with debug assertions (the store opens with the
//! test key only then), and with the test binary on a PATH without
//! `rust-analyzer` for the no-LSP numbers:
//!
//! ```text
//! CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true cargo test --release \
//!   --target-dir target/probe -p kludge-core scroll_perf -- --ignored --nocapture
//! ```
//!
//! `KLUDGE_SCROLL_FILES=a,b` limits the files (`a` `b` `c`);
//! `KLUDGE_SCROLL_LOAD=n` spins n threads meanwhile (a `cargo check`'s
//! stand-in), `KLUDGE_SCROLL_LOAD_QOS=utility` at the background class;
//! `KLUDGE_SCROLL_WAIT=s` polls s seconds after the open (a language
//! server's start-up); `KLUDGE_SCROLL_EMBED=bundled` (the index probe)
//! embeds with the real model under `$HOME/.kludge/models`;
//! `KLUDGE_QOS=off` turns the QoS classes off for an A/B.
use super::test_support::*;
use super::*;
use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kludge_ipc::{GlyphWidths, NormalizingBackend, ServerMsg, WireBackend};
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::{Terminal, TerminalOptions, Viewport};

pub(super) const W: u16 = 200;
pub(super) const H: u16 = 50;

/// A `Write` that counts and drops: the client's terminal.
struct Sink(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl std::io::Write for Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0
            .fetch_add(b.len(), std::sync::atomic::Ordering::Relaxed);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// One key's cost, stage by stage.
#[derive(Default, Clone, Copy)]
pub(super) struct Sample {
    pub(super) handle: Duration,
    pub(super) poll: Duration,
    pub(super) render: Duration,
    /// `Terminal::draw` minus the render: ratatui's diff, the
    /// normalizing pass, the `WireCell` conversion, the skip scan.
    pub(super) flush: Duration,
    pub(super) encode: Duration,
    /// Socket write to the reader thread's decoded message.
    pub(super) socket: Duration,
    /// The client: mirror update + blit (ratatui diff + escape writes).
    pub(super) client: Duration,
    cells: usize,
    bytes: usize,
    esc: usize,
}

impl Sample {
    pub(super) fn server(&self) -> Duration {
        self.handle + self.poll + self.render + self.flush
    }
    pub(super) fn total(&self) -> Duration {
        self.server() + self.encode + self.socket + self.client
    }
}

/// The server's terminal, the socket pair and the client's mirror.
pub(super) struct Pipe {
    term: Terminal<NormalizingBackend<WireBackend>>,
    frames: mpsc::Receiver<ServerMsg>,
    sock: UnixStream,
    decoded: mpsc::Receiver<ServerMsg>,
    screen: Buffer,
    client: Terminal<CrosstermBackend<Sink>>,
    written: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Pipe {
    pub(super) fn new() -> Self {
        let (tx, frames) = mpsc::channel();
        let term = Terminal::new(NormalizingBackend::new(
            WireBackend::new(W, H, tx),
            GlyphWidths::default(),
        ))
        .unwrap();
        let (sock, mut far) = UnixStream::pair().unwrap();
        let (dtx, decoded) = mpsc::channel();
        std::thread::Builder::new()
            .name("kludge-probe-reader".into())
            .spawn(move || {
                while let Ok(msg) = kludge_ipc::read_msg::<_, ServerMsg>(&mut far) {
                    if dtx.send(msg).is_err() {
                        return;
                    }
                }
            })
            .unwrap();
        let area = Rect::new(0, 0, W, H);
        let written = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let client = Terminal::with_options(
            CrosstermBackend::new(Sink(written.clone())),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        Self {
            term,
            frames,
            sock,
            decoded,
            screen: Buffer::empty(area),
            client,
            written,
        }
    }

    /// One frame through the whole path; the caller already handled the
    /// key and polled.
    pub(super) fn frame(&mut self, app: &mut App, s: &mut Sample) {
        let t = Instant::now();
        let mut render = Duration::ZERO;
        let mut skip: Vec<(u16, u16)> = Vec::new();
        // As `WireFrontend::draw` does.
        let _ = self.term.draw(|frame| {
            let r = Instant::now();
            app.render(frame);
            render = r.elapsed();
            let buf = frame.buffer_mut();
            let area = buf.area;
            for y in area.top()..area.bottom() {
                for x in area.left()..area.right() {
                    if buf[(x, y)].skip {
                        skip.push((x, y));
                    }
                }
            }
        });
        s.render = render;
        s.flush = t.elapsed() - render;

        let t = Instant::now();
        let msgs: Vec<ServerMsg> = self.frames.try_iter().collect();
        let mut wire = Vec::new();
        for m in &msgs {
            if let ServerMsg::Frame { cells, .. } = m {
                s.cells += cells.len();
            }
            kludge_ipc::write_msg(&mut wire, m).unwrap();
        }
        s.encode = t.elapsed();
        s.bytes = wire.len();

        let t = Instant::now();
        self.sock.write_all(&wire).unwrap();
        let got: Vec<ServerMsg> = (0..msgs.len())
            .map(|_| self.decoded.recv().unwrap())
            .collect();
        s.socket = t.elapsed();

        // As `client::paint_loop` and `client::blit` do.
        let t = Instant::now();
        let mut cursor = None;
        for m in got {
            if let ServerMsg::Frame {
                cells,
                cursor: cur,
                cursor_visible,
                skip,
            } = m
            {
                if !cells.is_empty() {
                    for y in 0..self.screen.area.height {
                        for x in 0..self.screen.area.width {
                            self.screen[(x, y)].skip = false;
                        }
                    }
                }
                for (x, y, c) in cells {
                    if self.screen.area.contains(Position::new(x, y)) {
                        self.screen[(x, y)] = c.to_cell();
                    }
                }
                for (x, y) in skip {
                    self.screen[(x, y)].skip = true;
                }
                if let Some(c) = cur {
                    cursor = cursor_visible.then_some(c);
                }
            }
        }
        let before = self.written.load(std::sync::atomic::Ordering::Relaxed);
        let screen = &self.screen;
        self.client
            .draw(|frame| {
                let area = frame.area();
                let buf = frame.buffer_mut();
                for y in 0..area.height.min(screen.area.height) {
                    for x in 0..area.width.min(screen.area.width) {
                        buf[(x, y)] = screen[(x, y)].clone();
                    }
                }
                if let Some((cx, cy)) = cursor {
                    frame.set_cursor_position(Position::new(cx, cy));
                }
            })
            .unwrap();
        s.client = t.elapsed();
        s.esc = self.written.load(std::sync::atomic::Ordering::Relaxed) - before;
    }
}

pub(super) fn key(c: char) -> Event {
    let m = if c.is_ascii_uppercase() {
        KeyModifiers::SHIFT
    } else {
        KeyModifiers::NONE
    };
    Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char(c), m))
}

pub(super) fn code(c: KeyCode) -> Event {
    Event::Key(crossterm::event::KeyEvent::new(c, KeyModifiers::NONE))
}

/// Handle `ev` and push one frame through the pipe.
pub(super) fn step(app: &mut App, pipe: &mut Pipe, ev: &Event) -> Sample {
    let mut s = Sample::default();
    let t = Instant::now();
    app.handle_event(ev);
    s.handle = t.elapsed();
    let t = Instant::now();
    app.poll_async();
    s.poll = t.elapsed();
    pipe.frame(app, &mut s);
    s
}

/// Keys whose frames are not measured (positioning).
fn quiet(app: &mut App, pipe: &mut Pipe, keys: &str) {
    for c in keys.chars() {
        step(app, pipe, &key(c));
    }
}

pub(super) fn pct(v: &[Duration], p: f64) -> Duration {
    let mut v = v.to_vec();
    v.sort();
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

pub(super) fn ms(d: Duration) -> String {
    format!("{:.2}", d.as_secs_f64() * 1e3)
}

fn report(file: &str, scenario: &str, v: &[Sample]) {
    let tot: Vec<Duration> = v.iter().map(Sample::total).collect();
    let n = v.len() as u32;
    let mean = |f: fn(&Sample) -> Duration| v.iter().map(f).sum::<Duration>() / n;
    let meanu = |f: fn(&Sample) -> usize| v.iter().map(f).sum::<usize>() / v.len();
    println!(
        "PROBE scroll {file:>3} {scenario:<10} n={:<3} total p50 {} p95 {} max {} ms | mean: handle {} poll {} render {} flush {} encode {} socket {} client {} | cells {} wire {} B esc {} B",
        v.len(),
        ms(pct(&tot, 0.5)),
        ms(pct(&tot, 0.95)),
        ms(pct(&tot, 1.0)),
        ms(mean(|s| s.handle)),
        ms(mean(|s| s.poll)),
        ms(mean(|s| s.render)),
        ms(mean(|s| s.flush)),
        ms(mean(|s| s.encode)),
        ms(mean(|s| s.socket)),
        ms(mean(|s| s.client)),
        meanu(|s| s.cells),
        meanu(|s| s.bytes),
        meanu(|s| s.esc),
    );
}

/// The three files: the repo's biggest, a mid-size one, a small one.
pub(super) fn files() -> Vec<(&'static str, std::path::PathBuf)> {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let all = [
        ("a", root.join("crates/kludge-tab-http/src/lib.rs")),
        ("b", root.join("crates/kludge-buffer/src/pass2.rs")),
        ("c", root.join("crates/kludge-buffer/src/block.rs")),
    ];
    let pick = std::env::var("KLUDGE_SCROLL_FILES").unwrap_or_else(|_| "a,b,c".into());
    all.into_iter()
        .filter(|(k, _)| pick.split(',').any(|p| p == *k))
        .map(|(k, p)| (k, p.canonicalize().unwrap()))
        .collect()
}

/// An `App` with `path` open in the Editor, settled, drawn once.
pub(super) fn open(path: &std::path::Path, pipe: &mut Pipe) -> App {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut app = test_app(test_services(), root);
    app.activate_named("Editor");
    app.perform_action(TabAction::OpenInEditorTab(path.to_path_buf()), &mut NoTty)
        .unwrap();
    // Drop the posted `IndexProject`: this measures the editor alone.
    let _ = app.tab_mut(app.active).take_pending_action();
    let settle = Instant::now();
    while app.poll_async() && settle.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    // `KLUDGE_SCROLL_WAIT=s`: keep polling that long first (a language
    // server's start-up work runs meanwhile).
    let wait: u64 = std::env::var("KLUDGE_SCROLL_WAIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(wait) {
        app.poll_async();
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut s = Sample::default();
    pipe.frame(&mut app, &mut s);
    app
}

pub(super) struct NoTty;

impl Frontend for NoTty {
    fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
        Ok(())
    }
    fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
        Ok(None)
    }
    fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
        Ok(Default::default())
    }
}

/// The four scenarios on one file, through the pipe.
fn scenarios(label: &str, path: &std::path::Path) {
    let mut pipe = Pipe::new();
    let mut app = open(path, &mut pipe);
    let lines = std::fs::read_to_string(path).unwrap().lines().count();

    // Cold `G`: the first pass parses every row once.
    let cold = step(&mut app, &mut pipe, &key('G'));
    println!(
        "PROBE scroll {label:>3} {} lines: cold first G {} ms (render {} ms)",
        lines,
        ms(cold.total()),
        ms(cold.render)
    );
    quiet(&mut app, &mut pipe, "gg");

    // `j` x100 from the middle.
    quiet(&mut app, &mut pipe, &format!("{}G", lines / 2));
    let j: Vec<Sample> = (0..100)
        .map(|_| step(&mut app, &mut pipe, &key('j')))
        .collect();
    report(label, "j x100", &j);

    // `PgDn` x50 from the top.
    quiet(&mut app, &mut pipe, "gg");
    let pg: Vec<Sample> = (0..50)
        .map(|_| step(&mut app, &mut pipe, &code(KeyCode::PageDown)))
        .collect();
    report(label, "PgDn x50", &pg);

    // `G` / `gg`, every key measured.
    let mut jumps = Vec::new();
    for _ in 0..20 {
        jumps.push(step(&mut app, &mut pipe, &key('G')));
        jumps.push(step(&mut app, &mut pipe, &key('g')));
        jumps.push(step(&mut app, &mut pipe, &key('g')));
    }
    report(label, "G/gg", &jumps);

    // `zz` from the bottom row of the screen, both keys measured.
    quiet(&mut app, &mut pipe, &format!("{}G", (lines / 3).max(1)));
    let mut zz = Vec::new();
    for _ in 0..30 {
        quiet(&mut app, &mut pipe, "L");
        zz.push(step(&mut app, &mut pipe, &key('z')));
        zz.push(step(&mut app, &mut pipe, &key('z')));
    }
    report(label, "zz", &zz);
}

/// `KLUDGE_SCROLL_LOAD=n`: n threads spinning for the whole run, the
/// stand-in for a background CPU load (ONNX's 4 intra-op threads, a
/// rust-analyzer `cargo check` on every core). Dropped at the end.
struct Load(
    Arc<std::sync::atomic::AtomicBool>,
    Vec<std::thread::JoinHandle<()>>,
);

impl Load {
    fn from_env() -> Self {
        let n: usize = std::env::var("KLUDGE_SCROLL_LOAD")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let threads = (0..n)
            .map(|i| {
                let stop = stop.clone();
                std::thread::Builder::new()
                    .name(format!("kludge-probe-load-{i}"))
                    .spawn(move || {
                        if std::env::var("KLUDGE_SCROLL_LOAD_QOS").as_deref() == Ok("utility") {
                            kludge_tab_api::qos::background_work();
                        }
                        let mut x = 0u64;
                        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                            x = std::hint::black_box(
                                x.wrapping_mul(6364136223846793005).wrapping_add(1),
                            );
                        }
                    })
                    .unwrap()
            })
            .collect();
        if n > 0 {
            println!("PROBE scroll: {n} spinning load threads");
        }
        Self(stop, threads)
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        for t in self.1.drain(..) {
            let _ = t.join();
        }
    }
}

#[test]
#[ignore]
fn scroll_perf_key_to_frame() {
    let _load = Load::from_env();
    for (label, path) in files() {
        scenarios(label, &path);
    }
}

/// The editor tab's render alone (no shell, no wire), same keys: what
/// `App::render` minus this is the shell's frame.
#[test]
#[ignore]
fn scroll_perf_tab_render_only() {
    for (label, path) in files() {
        let mut pipe = Pipe::new();
        let mut app = open(path.as_path(), &mut pipe);
        let lines = std::fs::read_to_string(&path).unwrap().lines().count();
        let mut term = Terminal::new(ratatui::backend::TestBackend::new(W, H)).unwrap();
        let mut render = |app: &mut App| {
            let mut d = Duration::ZERO;
            term.draw(|f| {
                let t = Instant::now();
                let a = f.area();
                app.tab_mut(app.active).render(
                    f,
                    Rect {
                        height: a.height - 1,
                        ..a
                    },
                );
                d = t.elapsed();
            })
            .unwrap();
            d
        };
        for c in "Ggg".chars() {
            app.handle_event(&key(c));
            render(&mut app);
        }
        for c in format!("{}G", lines / 2).chars() {
            app.handle_event(&key(c));
            render(&mut app);
        }
        let j: Vec<Duration> = (0..100)
            .map(|_| {
                app.handle_event(&key('j'));
                render(&mut app)
            })
            .collect();
        println!(
            "PROBE tab-render {label:>3} j x100: p50 {} p95 {} max {} ms",
            ms(pct(&j, 0.5)),
            ms(pct(&j, 0.95)),
            ms(pct(&j, 1.0))
        );
    }
}

/// The project index running behind the editor: file (a) open, its
/// `IndexProject` performed (the repo indexed into the test store), then
/// (1) how many frames an idle session draws per second while the job
/// runs (the real `App::run` loop, no key), (2) `j` x100 key-to-frame
/// meanwhile. The fake embedder by default (the walk, chunking, SQLite
/// and FTS writes are real; `KLUDGE_SCROLL_LOAD` stands in for ONNX);
/// `KLUDGE_SCROLL_EMBED=bundled` uses the real bundled model from
/// `~/.kludge/models/bge-small-en-v1.5` - run it under a scratch `HOME`.
#[test]
#[ignore]
fn scroll_perf_during_index() {
    let _load = Load::from_env();
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let path = root.join("crates/kludge-tab-http/src/lib.rs");
    let embed = if std::env::var("KLUDGE_SCROLL_EMBED").as_deref() == Ok("bundled") {
        let mut cfg = Config::default().router.embeddings;
        cfg.backend = kludge_config::EmbeddingBackend::Bundled;
        cfg.model = "bge-small-en-v1.5".into();
        let e = kludge_agents::embeddings::EmbeddingClient::new(cfg);
        println!(
            "PROBE index: bundled embedder, unavailable: {:?}",
            e.unavailable_reason()
        );
        Arc::new(e)
    } else {
        Arc::new(kludge_agents::embeddings::EmbeddingClient::with_fake_model(
            Duration::ZERO,
            Duration::ZERO,
        ))
    };
    let mut app = test_app(test_services_with_embed(Config::default(), embed), root);
    app.activate_named("Editor");
    app.perform_action(TabAction::OpenInEditorTab(path.clone()), &mut NoTty)
        .unwrap();
    // The posted `IndexProject` starts the background index.
    app.perform_pending_actions(&mut NoTty).unwrap();
    let started = Instant::now();
    let mut pipe = Pipe::new();
    let mut s = Sample::default();
    pipe.frame(&mut app, &mut s);

    // (1) Idle draws while the job runs: 4.5 s of the real loop, no key;
    // the first 1.5 s are `App::run`'s own settle window, so only the
    // last 3 s count.
    struct Idle {
        term: Terminal<ratatui::backend::TestBackend>,
        from: Instant,
        until: Instant,
        draws: usize,
        render: Duration,
    }
    impl Frontend for Idle {
        fn draw(&mut self, app: &mut App) -> std::io::Result<()> {
            let t = Instant::now();
            let _ = self.term.draw(|f| app.render(f));
            if t >= self.from {
                self.draws += 1;
                self.render += t.elapsed();
            }
            Ok(())
        }
        fn next_event(&mut self, timeout: Duration) -> std::io::Result<Option<Event>> {
            std::thread::sleep(timeout);
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
        fn finished(&self) -> bool {
            Instant::now() >= self.until
        }
    }
    // Past the settle window of the open first.
    std::thread::sleep(Duration::from_millis(1600));
    let busy = app
        .chat
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .index_jobs_running()
        > 0;
    let mut fe = Idle {
        term: Terminal::new(ratatui::backend::TestBackend::new(W, H)).unwrap(),
        from: Instant::now() + Duration::from_millis(1500),
        until: Instant::now() + Duration::from_millis(4500),
        draws: 0,
        render: Duration::ZERO,
    };
    app.run(&mut fe).unwrap();
    println!(
        "PROBE index idle: job running={busy} -> {} draws in 3 s ({} ms rendering)",
        fe.draws,
        ms(fe.render)
    );

    // (2) Keys while it still runs.
    let lines = std::fs::read_to_string(&path).unwrap().lines().count();
    quiet(&mut app, &mut pipe, &format!("{}G", lines / 2));
    let j: Vec<Sample> = (0..100)
        .map(|_| step(&mut app, &mut pipe, &key('j')))
        .collect();
    let still = app
        .chat
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .index_jobs_running()
        > 0;
    report("a", "j idx", &j);
    println!(
        "PROBE index: still running after the keys={still} ({} s since start)",
        started.elapsed().as_secs()
    );
}

/// For a sampling profiler (`sample <pid>`): `j` / `k` through the pipe on
/// the first selected file for `KLUDGE_SCROLL_SECS` (15) seconds.
#[test]
#[ignore]
fn scroll_perf_profile_loop() {
    let (_, path) = files().remove(0);
    let mut pipe = Pipe::new();
    let mut app = open(&path, &mut pipe);
    let lines = std::fs::read_to_string(&path).unwrap().lines().count();
    quiet(&mut app, &mut pipe, &format!("{}G", lines / 2));
    let secs: u64 = std::env::var("KLUDGE_SCROLL_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(15);
    println!("PROBE profile loop pid {}", std::process::id());
    let t = Instant::now();
    let mut n = 0u64;
    while t.elapsed() < Duration::from_secs(secs) {
        let c = if (n / 60) % 2 == 0 { 'j' } else { 'k' };
        step(&mut app, &mut pipe, &key(c));
        n += 1;
    }
    println!("PROBE profile loop: {n} frames");
}

/// Whether a held key coalesces: 100 `j` queued at once (a key repeat
/// faster than the frame), through the real `App::run` loop. Counts the
/// draws and the time to drain the queue.
#[test]
#[ignore]
fn scroll_perf_held_key_draws() {
    struct Burst {
        term: Terminal<ratatui::backend::TestBackend>,
        keys: std::collections::VecDeque<Event>,
        draws: usize,
        start: Option<Instant>,
        drained: Option<Duration>,
        idle_after: usize,
    }
    impl Frontend for Burst {
        fn draw(&mut self, app: &mut App) -> std::io::Result<()> {
            self.draws += 1;
            let _ = self.term.draw(|f| app.render(f));
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            let ev = self.keys.pop_front();
            if ev.is_some() && self.start.is_none() {
                self.start = Some(Instant::now());
            }
            if ev.is_none() {
                if self.drained.is_none() {
                    self.drained = self.start.map(|s| s.elapsed());
                }
                self.idle_after += 1;
            }
            Ok(ev)
        }
        fn input_pending(&mut self) -> bool {
            !self.keys.is_empty()
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
        fn finished(&self) -> bool {
            self.idle_after > 0
        }
    }
    for (label, path) in files() {
        let mut pipe = Pipe::new();
        let mut app = open(path.as_path(), &mut pipe);
        let lines = std::fs::read_to_string(&path).unwrap().lines().count();
        quiet(&mut app, &mut pipe, &format!("{}G", lines / 2));
        let mut fe = Burst {
            term: Terminal::new(ratatui::backend::TestBackend::new(W, H)).unwrap(),
            keys: (0..100).map(|_| key('j')).collect(),
            draws: 0,
            start: None,
            drained: None,
            idle_after: 0,
        };
        app.run(&mut fe).unwrap();
        println!(
            "PROBE held-j {label:>3}: 100 keys queued -> {} draws, drained in {} ms",
            fe.draws,
            ms(fe.drained.unwrap_or_default())
        );
    }
}
