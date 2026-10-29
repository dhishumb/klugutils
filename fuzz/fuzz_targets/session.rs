//! Session files (`~/.ermine/sessions/*.toml`). The parser lives in the app crate,
//! which links CEF; `session.rs` itself needs only `toml` and `crate::ermine_dir`, so it
//! is compiled in here as a module. Each restored tab is rebuilt as the core pane model
//! the shell makes of it (`open_session_tab`) and laid out.
//!
//! Invariants: nothing panics; what Ermine writes it reads back and writes the same again.

#![no_main]

#[allow(dead_code)]
#[path = "../../crates/ermine-app/src/session.rs"]
mod session;

use ermine_core::panes::{Layout, NewPosition, Rect, Tab};
use libfuzzer_sys::fuzz_target;

/// What `session.rs` calls for its directory; never used by the functions fuzzed here.
fn ermine_dir() -> std::path::PathBuf {
    std::env::temp_dir()
}

fn restore(saved: &session::SessionTab) {
    let mut panes = saved.pane_list().into_iter();
    let Some(first) = panes.next() else {
        return;
    };
    let mut tab = Tab::new(first, Layout::Tile, 0.5, 1);
    for p in panes.take(64) {
        tab.add(p, NewPosition::Stack);
    }
    tab.focus(saved.focused.min(tab.len() - 1));
    if let Some(layout) = saved.layout.as_deref().and_then(Layout::parse) {
        tab.set_layout(layout);
    }
    if let Some(r) = saved.ratio {
        tab.set_ratio(r as f32);
    }
    if let Some(m) = saved.masters {
        tab.set_masters(m);
    }
    tab.set_name(saved.name.clone());
    tab.set_pinned(saved.pinned);
    for (w, h) in [(1280, 800), (10, 10), (0, 0)] {
        let rects = tab.rects(Rect::new(0, 0, w, h), 3);
        assert_eq!(
            rects.len(),
            if tab.layout() == Layout::Monocle {
                1
            } else {
                tab.len()
            }
        );
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(s) = session::from_text(text) else {
        return;
    };
    for tab in s
        .tabs
        .iter()
        .chain(s.windows.iter().flat_map(|w| &w.tabs))
        .take(64)
    {
        restore(tab);
    }
    let written = session::to_text(&s);
    let back = session::from_text(&written).expect("a written session must parse");
    assert_eq!(session::to_text(&back), written);
});
