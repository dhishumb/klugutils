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

/// About `n` lines of generated `lang` source (`rs`, `py`, `ts`, `md`):
/// a realistic block repeated, numbered so no two rows hash alike.
pub(super) fn gen_text(lang: &str, n: usize) -> String {
    let mut s = String::new();
    let mut i = 0usize;
    while s.lines().count() < n {
        let block = match lang {
            "rs" => format!(
                "/// Doc comment for item {i}.\n\
                 pub fn item_{i}(x: u32, name: &str) -> Option<String> {{\n    \
                 let total = x.wrapping_mul({i}) + 1; // a comment\n    \
                 if total % 3 == 0 {{\n        \
                 return Some(format!(\"{{name}}-{{total}}\"));\n    \
                 }}\n    \
                 let v: Vec<u32> = (0..x).map(|k| k * 2).collect();\n    \
                 match v.len() {{\n        \
                 0 => None,\n        \
                 n => Some(n.to_string()),\n    \
                 }}\n\
                 }}\n\n"
            ),
            "py" => format!(
                "class Item{i}:\n    \
                 \"\"\"Docstring for item {i}.\"\"\"\n\n    \
                 def __init__(self, x, name):\n        \
                 self.x = x * {i}\n        \
                 self.name = name  # a comment\n\n    \
                 def total(self):\n        \
                 if self.x % 3 == 0:\n            \
                 return f\"{{self.name}}-{{self.x}}\"\n        \
                 return [k * 2 for k in range(self.x)]\n\n\n"
            ),
            "ts" => format!(
                "export function item{i}(x: number, name: string): string | undefined {{\n  \
                 const total = x * {i} + 1; // a comment\n  \
                 if (total % 3 === 0) {{\n    \
                 return `${{name}}-${{total}}`;\n  \
                 }}\n  \
                 const v = Array.from({{ length: x }}, (_, k) => k * 2);\n  \
                 return v.length ? String(v.length) : undefined;\n\
                 }}\n\n"
            ),
            _ => format!(
                "## Section {i}\n\n\
                 Some prose about section {i}, with `code` and a [link](https://example.com/{i}).\n\n\
                 - a bullet item\n\
                 - another bullet\n\n\
                 ```rust\n\
                 let x = {i};\n\
                 ```\n\n"
            ),
        };
        s.push_str(&block);
        i += 1;
    }
    s
}

/// Keys as a person types prose or code: words, a mistyped letter taken
/// back with Backspace every few words, Enter about every 60 characters.
fn typed_mixed(n: usize) -> Vec<Event> {
    let words = [
        "let",
        "value",
        "=",
        "compute(x,",
        "y);",
        "if",
        "ok",
        "{",
        "return",
        "}",
    ];
    let mut out = Vec::new();
    let mut col = 0;
    let mut i = 0;
    while out.len() < n {
        let w = words[i % words.len()];
        for c in w.chars() {
            out.push(key(c));
        }
        if i % 4 == 3 {
            out.push(key('q'));
            out.push(code(KeyCode::Backspace));
        }
        col += w.len() + 1;
        if col > 60 {
            out.push(code(KeyCode::Enter));
            col = 0;
        } else {
            out.push(key(' '));
        }
        i += 1;
    }
    out.truncate(n);
    out
}

/// The language server for `lang` is on this process's `PATH`.
fn server_on_path(lang: &str) -> bool {
    let prog = match lang {
        "rs" => "rust-analyzer",
        "py" => "pyright-langserver",
        "ts" => "typescript-language-server",
        _ => return false,
    };
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
}

/// One editor typing case of the matrix.
struct Case {
    lang: &'static str,
    lines: usize,
    git: bool,
    folds: bool,
}

/// A scratch project holding the case's file (and the marker a language
/// server roots at), optionally a git repo with the file committed and
/// then changed in three places (git signs present).
fn case_file(c: &Case) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = crate::search::test_dir(&format!("typing-{}-{}", c.lang, c.lines));
    let (rel, marker): (&str, Option<(&str, &str)>) = match c.lang {
        "rs" => (
            "src/lib.rs",
            Some((
                "Cargo.toml",
                "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            )),
        ),
        "py" => (
            "probe.py",
            Some(("pyproject.toml", "[project]\nname = \"probe\"\n")),
        ),
        "ts" => (
            "index.ts",
            Some((
                "tsconfig.json",
                "{ \"compilerOptions\": { \"strict\": true } }\n",
            )),
        ),
        _ => ("notes.md", None),
    };
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    if let Some((m, body)) = marker {
        std::fs::write(dir.join(m), body).unwrap();
    }
    let text = gen_text(c.lang, c.lines);
    std::fs::write(&path, &text).unwrap();
    if c.git {
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(["-c", "user.name=probe", "-c", "user.email=probe@localhost"])
                .args(args)
                .current_dir(&dir)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "probe"]);
        // Three changed rows: the gutter has signs, the diff has hunks.
        let mut rows: Vec<String> = text.lines().map(String::from).collect();
        let n = rows.len();
        for r in [n / 5, n / 2 + 7, n - n / 5] {
            rows[r].push_str(" // changed");
        }
        std::fs::write(&path, rows.join("\n") + "\n").unwrap();
    }
    (dir.clone(), path.canonicalize().unwrap())
}

/// Server-side cost of one key: handle + poll + render + flush.
fn server_report(label: &str, v: &[Sample]) {
    let srv: Vec<Duration> = v.iter().map(Sample::server).collect();
    let tot: Vec<Duration> = v.iter().map(Sample::total).collect();
    let n = v.len() as u32;
    let mean = |f: fn(&Sample) -> Duration| v.iter().map(f).sum::<Duration>() / n;
    let worst = v
        .iter()
        .max_by_key(|s| s.server())
        .copied()
        .unwrap_or_default();
    // Which keys the three slowest were (0 = the first typed).
    let mut order: Vec<usize> = (0..v.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(v[i].server()));
    let slowest: Vec<String> = order
        .iter()
        .take(3)
        .map(|&i| format!("#{i}:{}", ms(v[i].server())))
        .collect();
    println!(
        "PROBE editor {label:<34} n={:<3} server p50 {} p95 {} max {} ms | total p50 {} p95 {} max {} | mean handle {} poll {} render {} | worst: handle {} poll {} render {} flush {} | slowest {}",
        v.len(),
        ms(pct(&srv, 0.5)),
        ms(pct(&srv, 0.95)),
        ms(pct(&srv, 1.0)),
        ms(pct(&tot, 0.5)),
        ms(pct(&tot, 0.95)),
        ms(pct(&tot, 1.0)),
        ms(mean(|s| s.handle)),
        ms(mean(|s| s.poll)),
        ms(mean(|s| s.render)),
        ms(worst.handle),
        ms(worst.poll),
        ms(worst.render),
        ms(worst.flush),
        slowest.join(" "),
    );
}

/// Stop every language server the probe's `Services` started, and wait
/// until the manager has none.
fn stop_servers(services: &Arc<Services>) {
    services.lsp.set_idle_shutdown(Some(Duration::ZERO));
    let t = Instant::now();
    while services.lsp.running_servers() > 0 && t.elapsed() < Duration::from_secs(10) {
        services
            .lsp
            .reap_idle(Instant::now() + Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// PROBE: the typing matrix - file size x language x where (mid-file /
/// end of file) x git changes x closed folds, in insert mode, every key
/// measured through the pipe; p50 / p95 / max of the server's work and
/// the worst key's stages.
///
/// `KLUDGE_TYPING_LANGS=rs,py,ts,md`, `KLUDGE_TYPING_SIZES=300,3000,11000,50000`,
/// `KLUDGE_TYPING_KEYS=200`, `KLUDGE_TYPING_PACE_MS=0` (a pause between
/// keys, so time-driven work - the git diff, folding ranges, a language
/// server's answers - lands among them as it does for a person typing),
/// `KLUDGE_TYPING_VARIANTS=plain,git,folds` and
/// `KLUDGE_TYPING_LSP_WAIT=s` (seconds polled after the open, for a
/// server's start-up), `KLUDGE_TYPING_STREAM=letters|mixed` (`mixed`:
/// words with a correction - Backspace - every few words and Enter about
/// every 60 characters, as a person types). A language server runs when
/// its binary is on `PATH`: run the binary with a `PATH` without them for
/// the no-LSP numbers; the label says `lsp:on` / `lsp:off`.
#[test]
#[ignore]
fn typing_perf_editor_matrix() {
    let env = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
    let langs = env("KLUDGE_TYPING_LANGS", "rs,py,ts,md");
    let sizes = env("KLUDGE_TYPING_SIZES", "300,3000,11000,50000");
    let variants = env("KLUDGE_TYPING_VARIANTS", "plain,git,folds");
    let keys: usize = env("KLUDGE_TYPING_KEYS", "200").parse().unwrap_or(200);
    let pace = Duration::from_millis(env("KLUDGE_TYPING_PACE_MS", "0").parse().unwrap_or(0));
    let lsp_wait = Duration::from_secs(env("KLUDGE_TYPING_LSP_WAIT", "0").parse().unwrap_or(0));
    let mixed = env("KLUDGE_TYPING_STREAM", "letters") == "mixed";
    for lang in langs.split(',') {
        let lang: &'static str = match lang {
            "rs" => "rs",
            "py" => "py",
            "ts" => "ts",
            _ => "md",
        };
        for size in sizes.split(',').filter_map(|s| s.parse::<usize>().ok()) {
            for variant in variants.split(',') {
                for at_end in [false, true] {
                    let c = Case {
                        lang,
                        lines: size,
                        git: variant == "git",
                        folds: variant == "folds",
                    };
                    let (dir, path) = case_file(&c);
                    let mut pipe = Pipe::new();
                    let mut app = open(&path, &mut pipe);
                    let t = Instant::now();
                    while t.elapsed() < lsp_wait {
                        app.poll_async();
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    if c.folds {
                        for k in "zM".chars() {
                            step(&mut app, &mut pipe, &key(k));
                        }
                    }
                    let go = if at_end {
                        "G".to_string()
                    } else {
                        format!("{}G", size / 2)
                    };
                    for k in go.chars() {
                        step(&mut app, &mut pipe, &key(k));
                    }
                    // Let the git diff of the open (and anything else the
                    // open asked for) land before the first key.
                    let t = Instant::now();
                    while t.elapsed() < Duration::from_millis(400) {
                        app.poll_async();
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    step(&mut app, &mut pipe, &key('o'));
                    let stream = if mixed {
                        typed_mixed(keys)
                    } else {
                        typed(keys)
                    };
                    let v: Vec<Sample> = stream
                        .iter()
                        .map(|k| {
                            if !pace.is_zero() {
                                std::thread::sleep(pace);
                            }
                            step(&mut app, &mut pipe, k)
                        })
                        .collect();
                    let label = format!(
                        "{lang} {size} {variant} {}{} lsp:{}",
                        if at_end { "eof" } else { "mid" },
                        if mixed { " mixed" } else { "" },
                        if server_on_path(lang) { "on" } else { "off" }
                    );
                    server_report(&label, &v);
                    let services = app.services.clone();
                    drop(app);
                    stop_servers(&services);
                    let _ = std::fs::remove_dir_all(&dir);
                }
            }
        }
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
