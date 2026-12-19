//! Linux: the daemon with no display (3.52.1, the user's "pluck is not
//! running after login" on a console login that starts X afterwards).

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::*;

/// No display anywhere in the environment.
fn no_display(c: &mut Command) -> &mut Command {
    c.env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
}

/// The daemon's log so far.
fn log(s: &Scratch) -> String {
    std::fs::read_to_string(s.path("pluck/pluck.log")).unwrap_or_default()
}

#[test]
fn by_hand_with_no_display_it_exits_75_and_status_says_why() {
    let s = scratch("by_hand_with_no_display_it_exits_75_and_status_says_why");
    let mut c = s.std_command(&bin(), &["daemon"], &s.path("home"));
    let started = Instant::now();
    let mut child = no_display(&mut c)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn pluck daemon");
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if started.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("still running after 20 s\n{}", log(&s));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(75), "{}", log(&s));
    assert!(!log(&s).contains("panicked"), "{}", log(&s));
    for args in [&["status"][..], &["daemon", "status"], &["doctor"]] {
        let o = pluck(&s, args);
        assert!(
            stdout(&o).contains("no display yet"),
            "`pluck {}` does not say why\n{}",
            args.join(" "),
            text(&o)
        );
    }
    s.finish();
}

/// `launchagent::label_for` (FNV-1a of `PLUCK_HOME`), as the unit sets
/// `PLUCK_UNIT`.
fn unit_label(home: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in home.as_os_str().as_encoded_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("com.dhishumb.pluck.scratch-{:08x}", h as u32)
}

#[test]
fn under_its_unit_with_no_display_it_waits_and_asks_the_user_manager() {
    let mut s = scratch("under_its_unit_with_no_display_it_waits_and_asks_the_user_manager");
    // The unit's copy: PLUCK_UNIT is its label, and no KLUG_SCRATCH (else
    // it is never the unit's). systemctl is a stand-in that records and
    // answers with an environment that has no DISPLAY yet.
    s.remove_env("KLUG_SCRATCH");
    let label = unit_label(&s.path("pluck"));
    s.set_env("PLUCK_UNIT", &label);
    let calls = s.path("systemctl.calls");
    s.install(
        "systemctl",
        &format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in *show-environment*) echo HOME=/x; echo LANG=C;; esac\nexit 0\n",
            calls.display()
        ),
    );
    let mut c = s.std_command(&bin(), &["daemon"], &s.path("home"));
    let mut child = no_display(&mut c)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn pluck daemon");
    let asked = klug_scenario::poll_until(Duration::from_secs(15), || {
        std::fs::read_to_string(&calls)
            .unwrap_or_default()
            .matches("show-environment")
            .count()
            >= 2
    });
    let still = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    let _ = child.wait();
    let l = log(&s);
    assert!(asked, "never asked the user manager twice\n{l}");
    assert!(still, "it exited instead of waiting\n{l}");
    assert_eq!(
        l.matches("no display yet").count(),
        1,
        "one line, then quiet\n{l}"
    );
    assert!(!l.contains("panicked"), "{l}");
    s.finish();
}
