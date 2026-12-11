// `ply keys` is a command, not a window: the real binary prints the
// keymap from a scratch config, exits with the code it says, and starts
// nothing (no plyd socket appears in its runtime dir). Scratch HOME /
// runtime / state dirs and PLY_NO_FOCUS, so a regression shows up as a
// timeout here rather than as a window in front of the user.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `ply keys <args>` with `config` as the config file: (code, stdout,
/// stderr). Panics if it is still running after 10 s.
fn ply_keys(tag: &str, config: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let dir = Scratch(PathBuf::from(format!(
        "/tmp/p{:x}{tag}",
        std::process::id()
    )));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let cfg = dir.0.join("config.toml");
    std::fs::write(&cfg, config).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ply"))
        .arg("keys")
        .args(args)
        .env("HOME", &dir.0)
        .env("XDG_RUNTIME_DIR", &dir.0)
        .env("XDG_CONFIG_HOME", &dir.0)
        .env("PLY_STATE_DIR", &dir.0)
        .env("PLY_CONFIG", &cfg)
        .env("PLY_NO_FOCUS", "1")
        .env_remove("PLY_SESSION")
        .env_remove("PLY_FOREGROUND")
        .env_remove("TATAMI_LAUNCH_PID")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ply");
    // Read while it runs: the JSON is larger than a pipe's buffer.
    let mut so = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        so.read_to_string(&mut s).unwrap();
        s
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("ply keys kept running: it opened a window");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let out = reader.join().unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    // Nothing listening was made: no plyd was started or asked for.
    let sockets: Vec<String> = walk(&dir.0)
        .into_iter()
        .filter(|p| {
            use std::os::unix::fs::FileTypeExt;
            std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_socket())
        })
        .map(|p| p.display().to_string())
        .collect();
    assert!(sockets.is_empty(), "sockets: {sockets:?}");
    (status.code(), out, err)
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        }
        out.push(p);
    }
    out
}

#[test]
fn json_tsv_and_text_from_the_binary() {
    let cfg = "[keys]\n\"cmd+y\" = \"zoom\"\n";
    let (code, out, err) = ply_keys("kj", cfg, &["--json"]);
    assert_eq!(code, Some(0), "{err}");
    // stderr is for problems: no log lines on a clean run.
    assert!(err.is_empty(), "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).expect("JSON");
    assert_eq!(v["schema"], 1);
    assert_eq!(v["product"], "ply");
    let rows = v["keys"].as_array().unwrap();
    assert!(rows.len() > 100, "{}", rows.len());
    assert!(
        rows.iter()
            // Folded with cmd+z's row: `cmd+z/y  zoom`.
            .any(
                |r| klug_help::expand_keys(r["keys"].as_str().unwrap()).contains(&"cmd+y".into())
                    && r["what"].as_str().unwrap().contains("zoom")
            ),
        "the config's cmd+y"
    );

    let (code, out, _) = ply_keys("kt", cfg, &["--tsv"]);
    assert_eq!(code, Some(0));
    assert_eq!(out.lines().count(), rows.len() + 1);
    assert!(out.lines().all(|l| l.split('\t').count() == 4));

    let (code, out, _) = ply_keys("kp", cfg, &["copy", "yank"]);
    assert_eq!(code, Some(0));
    assert!(out.lines().count() >= 1 && out.lines().count() < 5, "{out}");
    assert!(out.contains("(copy mode"), "{out}");
}

#[test]
fn exit_codes_from_the_binary() {
    let (code, out, err) = ply_keys("kn", "", &["qqxzzv"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(out.is_empty(), "{out}");
    let (code, out, err) = ply_keys("ku", "", &["--yaml"]);
    assert_eq!(code, Some(2), "{err}");
    assert!(out.is_empty() && err.contains("usage: ply keys"), "{err}");
}
