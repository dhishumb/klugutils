//! PROBE (not a gate): typing, key to frame, through the daemon's whole
//! path - the same pipe as `scroll_perf_tests` (`App::handle_event`,
//! `poll_async`, `App::render` into a `NormalizingBackend<WireBackend>`,
//! the bincode frame, a Unix socket, the client's mirror and blit), at
//! 200x50.
//!
//! Scenarios: the chat input over an empty transcript, a long one and a
//! very long one (normal and maximized chat), a long typed line; and the
//! Editor in insert mode on the scroll probe's three files.
//!
//! ```text
//! CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true cargo test --release \
//!   --target-dir target/probe -p kludge-core typing_perf -- --ignored --nocapture
//! ```
//!
//! The regression gate (`typing_in_a_long_transcript_stays_cheap`) runs
//! in every `cargo test`.
use super::scroll_perf_tests::{NoTty, Pipe, Sample, code, files, key, ms, open, pct, step};
use super::test_support::*;
use super::*;
use std::time::{Duration, Instant};

/// A transcript of `exchanges` user / assistant pairs: each answer is
/// 24 lines, some long enough to wrap at 200 columns.
pub(super) fn fill_transcript(app: &App, exchanges: usize) {
    let mut chat = app.chat.lock().unwrap_or_else(|e| e.into_inner());
    let long = "word ".repeat(60);
    for i in 0..exchanges {
        let mut body = String::new();
        for l in 0..24 {
            if l % 6 == 0 {
                body.push_str(&format!("line {l} of answer {i}: {long}\n"));
            } else {
                body.push_str(&format!(
                    "    let x_{l} = compute({i}, {l}); // a code line\n"
                ));
            }
        }
        chat.push_exchange_for_test(
            &format!("question number {i} about the code"),
            "echo",
            &body,
        );
    }
}

fn chat_app(exchanges: usize, maximized: bool) -> App {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut app = test_app(test_services(), root);
    fill_transcript(&app, exchanges);
    app.focus_chat();
    if maximized {
        app.chat_state = ChatState::Maximized;
    }
    app
}

/// The keys typed: letters and spaces, never `@` (the picker on an
/// empty input) and never Enter.
fn typed(n: usize) -> Vec<Event> {
    let text = "the quick brown fox jumps over the lazy dog ";
    text.chars().cycle().take(n).map(key).collect()
}

fn report(label: &str, v: &[Sample]) {
    let tot: Vec<Duration> = v.iter().map(Sample::total).collect();
    let n = v.len() as u32;
    let mean = |f: fn(&Sample) -> Duration| v.iter().map(f).sum::<Duration>() / n;
    println!(
        "PROBE typing {label:<28} n={:<3} total p50 {} p95 {} max {} ms | mean: handle {} poll {} render {} flush {} client {}",
        v.len(),
        ms(pct(&tot, 0.5)),
        ms(pct(&tot, 0.95)),
        ms(pct(&tot, 1.0)),
        ms(mean(|s| s.handle)),
        ms(mean(|s| s.poll)),
        ms(mean(|s| s.render)),
        ms(mean(|s| s.flush)),
        ms(mean(|s| s.client)),
    );
}

fn type_into(app: &mut App, pipe: &mut Pipe, keys: &[Event]) -> Vec<Sample> {
    keys.iter().map(|k| step(app, pipe, k)).collect()
}

#[test]
#[ignore]
fn typing_perf_chat_input() {
    for (exchanges, maximized) in [(0, false), (200, false), (2000, false), (2000, true)] {
        let mut pipe = Pipe::new();
        let mut app = chat_app(exchanges, maximized);
        let mut s = Sample::default();
        pipe.frame(&mut app, &mut s);
        let v = type_into(&mut app, &mut pipe, &typed(100));
        let label = format!("chat {exchanges} ex{}", if maximized { " max" } else { "" });
        report(&label, &v);
    }
    // A long line already typed (2,000 chars), then 100 more keys.
    let mut pipe = Pipe::new();
    let mut app = chat_app(200, false);
    for k in typed(2000) {
        app.handle_event(&k);
    }
    let mut s = Sample::default();
    pipe.frame(&mut app, &mut s);
    let v = type_into(&mut app, &mut pipe, &typed(100));
    report("chat 200 ex, 2k-char input", &v);
    // Backspace in the long line.
    let bs: Vec<Event> = (0..100).map(|_| code(KeyCode::Backspace)).collect();
    let v = type_into(&mut app, &mut pipe, &bs);
    report("chat 200 ex, backspace", &v);

    // Typing while an answer streams: a token lands before every key.
    for exchanges in [200usize, 2000] {
        let mut pipe = Pipe::new();
        let mut app = chat_app(exchanges, false);
        let mut s = Sample::default();
        pipe.frame(&mut app, &mut s);
        let v: Vec<Sample> = typed(100)
            .iter()
            .map(|k| {
                app.chat
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .stream_token_for_test("streamer", "tok ");
                step(&mut app, &mut pipe, k)
            })
            .collect();
        report(&format!("chat {exchanges} ex, streaming"), &v);
    }
}

/// For a sampling profiler (`sample <pid>`): insert-mode typing and
/// backspace on the first selected file for `KLUDGE_SCROLL_SECS` (15).
#[test]
#[ignore]
fn typing_perf_editor_profile_loop() {
    let (_, path) = files().remove(0);
    let mut pipe = Pipe::new();
    let mut app = open(&path, &mut pipe);
    let lines = std::fs::read_to_string(&path).unwrap().lines().count();
    for c in format!("{}G", lines / 2).chars() {
        step(&mut app, &mut pipe, &key(c));
    }
    step(&mut app, &mut pipe, &key('o'));
    let secs: u64 = std::env::var("KLUDGE_SCROLL_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(15);
    println!("PROBE typing profile loop pid {}", std::process::id());
    let t = Instant::now();
    let mut n = 0u64;
    while t.elapsed() < Duration::from_secs(secs) {
        let ev = if (n / 20).is_multiple_of(2) {
            key('x')
        } else {
            code(KeyCode::Backspace)
        };
        step(&mut app, &mut pipe, &ev);
        n += 1;
    }
    println!("PROBE typing profile loop: {n} frames");
    step(&mut app, &mut pipe, &code(KeyCode::Esc));
}

#[test]
#[ignore]
fn typing_perf_editor_insert() {
    for (label, path) in files() {
        let mut pipe = Pipe::new();
        let mut app = open(&path, &mut pipe);
        let lines = std::fs::read_to_string(&path).unwrap().lines().count();
        for c in format!("{}G", lines / 2).chars() {
            step(&mut app, &mut pipe, &key(c));
        }
        // `o`: a new line below, insert mode.
        step(&mut app, &mut pipe, &key('o'));
        let v = type_into(&mut app, &mut pipe, &typed(100));
        report(&format!("editor {label} insert ({lines} lines)"), &v);
        let bs: Vec<Event> = (0..50).map(|_| code(KeyCode::Backspace)).collect();
        let v = type_into(&mut app, &mut pipe, &bs);
        report(&format!("editor {label} backspace"), &v);
        // Leave the buffer clean so nothing is left dirty in SharedDocs.
        step(&mut app, &mut pipe, &code(KeyCode::Esc));
        for c in "u".chars().cycle().take(5) {
            step(&mut app, &mut pipe, &key(c));
        }
        let _ = app.perform_pending_actions(&mut NoTty);
    }
}

fn screen_text(term: &ratatui::Terminal<ratatui::backend::TestBackend>) -> String {
    let buf = term.backend().buffer();
    let mut s = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            s.push_str(buf[(x, y)].symbol());
        }
        s.push('\n');
    }
    s
}

/// A key in the chat input re-wraps none of the transcript: the frame
/// reuses the view's layout. The newest answer stays on screen and the
/// typed text shows.
#[test]
fn a_key_in_the_chat_input_wraps_no_transcript() {
    let mut app = chat_app(200, false);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
    let wrapped = app.chat_view.layout_wraps();
    assert!(
        wrapped >= 400,
        "the first frame lays the transcript out: {wrapped}"
    );
    for k in typed(30) {
        app.handle_event(&k);
        app.poll_async();
        term.draw(|f| app.render(f)).unwrap();
    }
    assert_eq!(
        app.chat_view.layout_wraps(),
        wrapped,
        "typing wrapped transcript entries again"
    );
    let screen = screen_text(&term);
    assert!(
        screen.contains("> the quick brown fox jumps over"),
        "{screen}"
    );
    assert!(
        screen.contains("let x_23 = compute(199, 23)"),
        "the newest answer's last line: {screen}"
    );
    // A system line is new transcript text: one entry wrapped, not all.
    app.chat
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push_system("a new line".into());
    term.draw(|f| app.render(f)).unwrap();
    assert_eq!(app.chat_view.layout_wraps(), wrapped + 1);
    assert!(screen_text(&term).contains("a new line"));
}

/// Typing over a long transcript stays cheap (before the layout cache a
/// key over 1,000 exchanges re-wrapped all of it: ~115 ms in release,
/// seconds in a debug build). The bound is generous on purpose.
#[test]
fn typing_in_a_long_transcript_stays_cheap() {
    let mut app = chat_app(1000, false);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
    let mut v: Vec<Duration> = typed(40)
        .iter()
        .map(|k| {
            let t = Instant::now();
            app.handle_event(k);
            term.draw(|f| app.render(f)).unwrap();
            t.elapsed()
        })
        .collect();
    v.sort();
    let median = v[v.len() / 2];
    assert!(
        median < Duration::from_millis(100),
        "a key over 1,000 exchanges took {median:?} (median)"
    );
}

/// The chat pane's render alone, per transcript size: what the chat
/// costs a frame whatever the key.
#[test]
#[ignore]
fn typing_perf_chat_render_only() {
    for exchanges in [0usize, 200, 2000, 10000] {
        let mut app = chat_app(exchanges, false);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        let mut v = Vec::new();
        for k in typed(60) {
            app.handle_event(&k);
            let mut d = Duration::ZERO;
            term.draw(|f| {
                let t = Instant::now();
                app.render(f);
                d = t.elapsed();
            })
            .unwrap();
            v.push(d);
        }
        println!(
            "PROBE chat-render {exchanges:>5} ex: p50 {} p95 {} max {} ms",
            ms(pct(&v, 0.5)),
            ms(pct(&v, 0.95)),
            ms(pct(&v, 1.0))
        );
    }
}
