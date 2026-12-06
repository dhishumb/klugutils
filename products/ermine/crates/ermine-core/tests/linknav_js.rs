//! Link navigation's page script (`crates/ermine-app/src/js/linknav.js`, on top of
//! `hints.js`) under Node in a small fake DOM (`tools/testpages/linknav/run.js`), one test
//! per scenario. Without `node` on PATH each test says SKIP and passes: the scripts are
//! plain JavaScript and the repository has no JavaScript engine of its own.

use std::path::Path;
use std::process::Command;

fn scenario(name: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = match Command::new("node")
        .arg(root.join("tools/testpages/linknav/run.js"))
        .arg(name)
        .output()
    {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP linknav.js {name}: no node on PATH");
            return;
        }
        Err(e) => panic!("node: {e}"),
    };
    assert!(
        out.status.success(),
        "linknav.js {name}:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("ok {name}")
    );
}

/// Document order across selector matches, pointer-cursor elements and shadow roots;
/// images, frames, named anchors and what sits inside a link are not stops.
#[test]
fn order() {
    scenario("order");
}

/// Hidden, zero-size, disabled, screen-reader-only, parked and inert elements are skipped.
#[test]
fn hidden() {
    scenario("hidden");
}

/// The first step starts in or below (above) the viewport; a fixed header is passed over
/// once the page is scrolled; a highlight scrolled away starts again where the reader is.
#[test]
fn start() {
    scenario("start");
}

/// No wrap at either end, no error, counts stop there too.
#[test]
fn ends() {
    scenario("ends");
}

/// A focused text field (input, textarea, contenteditable, in a shadow root) keeps the keys.
#[test]
fn field() {
    scenario("field");
}

/// The highlight goes with its element, the URL, `pagehide`, hiding, and `clear`.
#[test]
fn removed() {
    scenario("removed");
}

/// A follow's answer per element type: link, button, text field, checkbox, covered link.
#[test]
fn follow() {
    scenario("follow");
}

/// The box: around its element, following scroll, in a closed shadow root, no page
/// attribute touched, never a stop.
#[test]
fn overlay() {
    scenario("overlay");
}

/// One scan for repeated steps; the box does not make the list stale, a page change does.
#[test]
fn cache() {
    scenario("cache");
}

/// hints.js `find` still answers as before `collect` was split out of it.
#[test]
fn hints() {
    scenario("hints");
}

#[test]
fn pure() {
    scenario("pure");
}

/// A broken page or a missing hints.js: null answers, no exception.
#[test]
fn quiet() {
    scenario("quiet");
}
