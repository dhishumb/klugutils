//! earwig's Python agent never samples itself as the app (seen live
//! 2026-12-21 on a real app: the agent's garbage-collection callback,
//! which runs on whatever thread collects, stood in a call's Busiest
//! functions as `_gc_watcher.<locals>.on_gc`, with a temp path).
//!
//! Runs the agent's sampling loop in a plain Python, on a thread whose
//! top frame is the agent's own code above the app's: the app's frame is
//! the leaf, the agent's is not seen. Needs Python 3.8 or later
//! (`$EARWIG_TEST_PYTHON`, else `python3`); prints why and passes without.

use std::path::Path;
use std::process::Command;

const SCRIPT: &str = r#"
import sys, threading, time
sys.dont_write_bytecode = True
sys.path.insert(0, sys.argv[1])
import earwig_agent as a

own_file = a._sample_loop.__code__.co_filename
ns = {}
# The agent's own code, as its gc callback is (compiled under its file).
exec(compile("def on_gc_like(stop):\n    while not stop[0]:\n        pass\n", own_file, "exec"), ns)
stop = [False]

def app_handler_for_earwig():
    ns["on_gc_like"](stop)

t = threading.Thread(target=app_handler_for_earwig)
t.start()
time.sleep(0.05)
codes, frames, lines, stacks, modname = {}, [], [], {}, {}
t0 = time.perf_counter()
timed = {"on": False, "order": {}}
a._sample_loop(sys._current_frames, threading.get_ident(), codes, frames, lines, stacks,
               modname, t0, t0 + 0.06, 0.005, timed)
stop[0] = True
t.join()
names = [f[0] for f in frames]
files = [f[2] for f in frames]
leaves = set()
for (thread, path), n in stacks.items():
    if path:
        leaves.add(frames[path[-1]][0])
print("names", names)
print("leaves", sorted(leaves))
assert "app_handler_for_earwig" in names, names
assert "on_gc_like" not in names, names
assert own_file not in files, files
assert "app_handler_for_earwig" in leaves, leaves
print("ok")
"#;

fn python() -> Option<String> {
    let mut c: Vec<String> = Vec::new();
    if let Ok(p) = std::env::var("EARWIG_TEST_PYTHON") {
        c.push(p);
    }
    c.push("python3".into());
    c.into_iter().find(|p| {
        Command::new(p)
            .args(["-c", "import sys; assert sys.version_info >= (3, 8)"])
            .status()
            .is_ok_and(|s| s.success())
    })
}

#[test]
fn the_agent_never_samples_its_own_code_as_the_apps() {
    let Some(py) = python() else {
        println!("SKIPPED: no Python 3.8 or later");
        return;
    };
    let agent = Path::new(env!("CARGO_MANIFEST_DIR")).join("agent");
    let out = Command::new(&py)
        .args(["-B", "-c", SCRIPT])
        .arg(&agent)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env_remove("EARWIG_AGENT_SOCK")
        .output()
        .expect("run python");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success() && text.contains("\nok"), "{text}");
}
