//! What every scenario starts from.

pub use kludge_scenario::keys::*;
pub use kludge_scenario::{Scratch, Term, TermOptions, ms, secs};
use std::path::PathBuf;
use std::time::Duration;

/// How long a first frame may take: a debug build, a fresh store, a
/// loaded machine (several scenarios run at once).
pub const START: Duration = Duration::from_secs(30);
/// How long a reaction to a key may take.
pub const REACT: Duration = Duration::from_secs(10);

/// The binary under test: the `kludge` this test binary was built with,
/// or `$KLUDGE_SCENARIO_BIN` - an older build, to show a new scenario
/// fails before its fix (`docs/TESTING.md`). Debug builds only: a
/// release binary ignores the test store key.
pub fn bin() -> PathBuf {
    std::env::var_os("KLUDGE_SCENARIO_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_kludge")))
}

/// A scratch home for [`bin`].
pub fn scratch(name: &str) -> Scratch {
    Scratch::new(bin(), name)
}

/// [`scratch`] with its server started.
pub fn started(name: &str) -> Scratch {
    let mut s = scratch(name);
    s.start_server();
    s
}

/// The status row's help hint: drawn once a session's first frame is up.
pub const READY: &str = "? keys";

/// A project in the scratch home: `proj/` with a `.git` marker,
/// `proj/src/app/core/deep.txt` (three folders down), `proj/README.txt`,
/// `proj/docs/guide.txt`; `loose/notes/todo.txt` in no project.
pub fn project(s: &Scratch) -> PathBuf {
    std::fs::create_dir_all(s.path("home/proj/.git")).unwrap();
    s.write("home/proj/src/app/core/deep.txt", "deep file line one\n");
    s.write("home/proj/README.txt", "readme\n");
    s.write("home/proj/docs/guide.txt", "guide\n");
    s.write("home/loose/notes/todo.txt", "todo\n");
    s.path("home/proj")
}

/// Wait for the first frame of a session (the status row's hint).
#[track_caller]
pub fn wait_ready(t: &Term) {
    t.wait_text(READY, START);
}

/// Wait until what was painted fills `rows` x `cols`.
#[track_caller]
pub fn wait_fills(t: &Term, rows: u16, cols: u16, timeout: Duration) {
    t.wait_until(&format!("the frame to fill {cols}x{rows}"), timeout, |s| {
        s.painted_extent() == (rows, cols)
    });
}
