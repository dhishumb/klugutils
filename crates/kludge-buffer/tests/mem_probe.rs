//! Heap cost of one open 10k-line buffer (editor-diet plan, per-buffer
//! bytes). `#[ignore]`d probe with its own counting allocator, so it
//! lives in its own test binary:
//! `CARGO_TARGET_DIR=target/probe cargo test --release -p kludge-buffer
//! --test mem_probe -- --ignored --nocapture`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use kludge_buffer::{Buffer, IndentWidth, RenderOpts, WhitespaceMode};
use ratatui::{Terminal, backend::TestBackend};

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        LIVE.fetch_add(n as isize - l.size() as isize, Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn live() -> isize {
    LIVE.load(Ordering::Relaxed)
}

fn rust_file(fns: usize) -> String {
    (0..fns)
        .map(|i| {
            format!(
                "/// Doc for f{i} (with [brackets]).\nfn f{i}(x: u32) -> u32 {{\n    let mut y = x; // c\n    if y > 1 {{\n        y += {i};\n    }}\n    y\n}}\n"
            )
        })
        .collect()
}

fn opts() -> RenderOpts {
    RenderOpts {
        whitespace: WhitespaceMode::Boundary,
        indent_guides: true,
        indent_width: IndentWidth::Auto,
        cursor_line: true,
        trailing_whitespace: true,
        bracket_pairs: true,
        rulers: Vec::new(),
        tab_width: 2,
        wrap: true,
        unicode_glyphs: false,
        ..RenderOpts::default()
    }
}

#[test]
#[ignore]
fn mem_probe_one_10k_line_buffer() {
    let text = rust_file(1250);
    let mut term = Terminal::new(TestBackend::new(160, 50)).unwrap();
    // Warm the process-wide syntax set / theme so they don't count.
    let mut warm = Buffer::scratch("[warm]".into());
    warm.replace("warm.rs", "fn a() {}\n".into(), Some("rs".into()));
    term.draw(|f| warm.render_with_opts(f, f.area(), true, &opts()))
        .unwrap();
    drop(warm);

    let base = live();
    let mut b = Buffer::scratch("[probe]".into());
    b.replace("probe.rs", text.clone(), Some("rs".into()));
    b.set_folding(true);
    let opened = live() - base;
    b.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::Char('G'),
        KeyModifiers::SHIFT,
    )));
    for _ in 0..3 {
        term.draw(|f| b.render_with_opts(f, f.area(), true, &opts()))
            .unwrap();
    }
    let at_end = live() - base;
    let text_chars = text.chars().count();
    println!(
        "MEM 10k-line buffer ({} lines, {} chars, {} text bytes): after open {} KB, rendered at end {} KB (render caches {} KB)",
        b.editor.lines.len(),
        text_chars,
        text.len(),
        opened / 1024,
        at_end / 1024,
        (at_end - opened) / 1024
    );
    b.shed_caches();
    let shed = live() - base;
    println!("MEM after shed_caches {} KB", shed / 1024);
}
