//! An app started by issei sees the user's login shell's environment
//! (what `.zprofile` and `.zshrc` export: a CA bundle, the proxy), with
//! the store's values over it; a shell that hangs or prints garbage
//! never stops a launch. Work-shaped: an app folder with its own
//! uv-style `.venv`, a `python` stand-in printing what it sees.
//!
//! Every test runs issei with `ISSEI_LOGIN_SHELL` pointing at a wrapper
//! that starts zsh on fixture startup files (`ZDOTDIR`), or at a broken
//! stand-in; nothing reads the developer's own startup files.

use std::{
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use issei::model::{App, AppKind, AppRole, Project};

/// The names the tests look for; taken out of issei's own environment
/// so only the fixture shell can bring them.
const WATCHED: [&str; 6] = [
    "REQUESTS_CA_BUNDLE",
    "SSL_CERT_FILE",
    "HTTPS_PROXY",
    "NO_PROXY",
    "CORP_API_TOKEN",
    "FROM_ZSHRC_ONLY",
];
const SECRET: &str = "shell-secret-value-xyz";

fn exe(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A project `p` with one app `svc` in `svc/`, its uv venv `svc/.venv`
/// (`pyvenv.cfg`, a `bin/python` that prints the watched names), a
/// task run as `python server.py`; the store's local env sets
/// `REQUESTS_CA_BUNDLE` (an imported value over the shell's).
fn work_project(home: &Path, root: &Path) {
    let svc = root.join("svc");
    std::fs::create_dir_all(svc.join(".venv/bin")).unwrap();
    std::fs::write(svc.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    std::fs::write(svc.join("server.py"), "print('server')\n").unwrap();
    // Names always; values only for the plain ones (never the token).
    exe(
        &svc.join(".venv/bin/python"),
        r#"#!/bin/sh
for k in REQUESTS_CA_BUNDLE SSL_CERT_FILE HTTPS_PROXY NO_PROXY FROM_ZSHRC_ONLY; do
  eval "v=\${$k-unset}"
  echo "seen $k=$v"
done
if [ -n "${CORP_API_TOKEN-}" ]; then echo "seen CORP_API_TOKEN (set)"; fi
case ":$PATH:" in *:/opt/fixture-bin:*) echo "seen PATH has the shell's dir";; esac
echo "seen PATH first ${PATH%%:*}"
exit 0
"#,
    );
    let mut app = App::new("svc", "svc", AppKind::Python);
    app.role = AppRole::Task;
    app.run = vec!["python".into(), "server.py".into()];
    let mut p = Project {
        id: None,
        slug: "p".into(),
        name: "p".into(),
        root: root.to_path_buf(),
        apps: vec![app],
        added_at: String::new(),
    };
    issei::db::Db::open(home)
        .unwrap()
        .insert_project(&mut p)
        .unwrap();
    let file = home.join("local.env");
    std::fs::write(&file, "REQUESTS_CA_BUNDLE=/imported/ca.pem\n").unwrap();
    let st = issei_cmd(home, None)
        .args(["import", "p", "svc", "--env", "local"])
        .arg(&file)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
}

/// Fixture startup files: `.zprofile` (login) and `.zshrc`
/// (interactive), the latter printing noise first; a wrapper that runs
/// zsh on them. `None` when this machine has no zsh.
fn zsh_shell(dir: &Path) -> Option<PathBuf> {
    let zsh = which::which("zsh").ok()?;
    let z = dir.join("zdot");
    std::fs::create_dir_all(&z).unwrap();
    std::fs::write(
        z.join(".zprofile"),
        "export HTTPS_PROXY=http://proxy.corp.example:8080\nexport PATH=/opt/fixture-bin:$PATH\n",
    )
    .unwrap();
    std::fs::write(
        z.join(".zshrc"),
        format!(
            "echo 'welcome to zsh'\nexport REQUESTS_CA_BUNDLE=/corp/ca.pem\nexport SSL_CERT_FILE=/corp/ca.pem\nexport NO_PROXY=.corp.example,localhost\nexport FROM_ZSHRC_ONLY=yes\nexport CORP_API_TOKEN={SECRET}\n"
        ),
    )
    .unwrap();
    let w = dir.join("login-zsh");
    exe(
        &w,
        &format!(
            "#!/bin/sh\nZDOTDIR='{}' exec '{}' \"$@\"\n",
            z.display(),
            zsh.display()
        ),
    );
    Some(w)
}

fn issei_cmd(home: &Path, shell: Option<&Path>) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_issei"));
    c.env("ISSEI_HOME", home).stdin(Stdio::null());
    for k in WATCHED {
        c.env_remove(k).env_remove(k.to_ascii_lowercase());
    }
    if let Some(s) = shell {
        c.env("ISSEI_LOGIN_SHELL", s);
    }
    c
}

/// `issei launch p --json` until the task is done (or `limit`), then
/// SIGTERM: the events, stdout and stderr as text.
fn launch(home: &Path, shell: &Path, limit: Duration) -> (Vec<serde_json::Value>, String, String) {
    let mut child = issei_cmd(home, Some(shell))
        .args(["launch", "p", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let errs = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut err, &mut s);
        s
    });
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            let _ = tx.send(l);
        }
    });
    let deadline = Instant::now() + limit;
    let mut seen = Vec::new();
    let mut text = String::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(line) = rx.recv_timeout(left) else {
            break;
        };
        text.push_str(&line);
        text.push('\n');
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        let end = matches!(
            v["type"].as_str(),
            Some("all_up" | "fail" | "down" | "exited")
        );
        seen.push(v);
        if end {
            break;
        }
    }
    let _ = nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    );
    let _ = child.wait();
    (seen, text, errs.join().unwrap())
}

fn output_lines(seen: &[serde_json::Value]) -> Vec<String> {
    seen.iter()
        .filter(|e| e["type"] == "output")
        .filter_map(|e| e["line"].as_str().map(str::to_string))
        .collect()
}

fn infos(seen: &[serde_json::Value]) -> Vec<String> {
    seen.iter()
        .filter(|e| e["type"] == "preflight" && e["level"] == "info")
        .filter_map(|e| e["text"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn the_app_sees_the_login_shell_s_exports_under_the_store_s_values() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(shell) = zsh_shell(tmp.path()) else {
        eprintln!("no zsh here: skipped");
        return;
    };
    let home = tmp.path().join("home");
    let root = tmp.path().join("work-repo");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    work_project(&home, &root);
    let (seen, text, errs) = launch(&home, &shell, Duration::from_secs(60));
    let lines = output_lines(&seen);
    let has = |l: &str| lines.iter().any(|x| x == l);
    // `.zshrc` (interactive only) and `.zprofile` (login only) both.
    assert!(has("seen SSL_CERT_FILE=/corp/ca.pem"), "{lines:?}\n{errs}");
    assert!(has("seen FROM_ZSHRC_ONLY=yes"), "{lines:?}");
    assert!(
        has("seen HTTPS_PROXY=http://proxy.corp.example:8080"),
        "{lines:?}"
    );
    assert!(has("seen NO_PROXY=.corp.example,localhost"), "{lines:?}");
    assert!(has("seen PATH has the shell's dir"), "{lines:?}");
    // The store's value over the shell's.
    assert!(has("seen REQUESTS_CA_BUNDLE=/imported/ca.pem"), "{lines:?}");
    // The venv still first on PATH.
    let venv_bin = root.canonicalize().unwrap().join("svc/.venv/bin");
    assert!(
        lines
            .iter()
            .any(|l| l == &format!("seen PATH first {}", venv_bin.display())
                || l == &format!("seen PATH first {}", root.join("svc/.venv/bin").display())),
        "{lines:?}"
    );
    assert!(has("seen CORP_API_TOKEN (set)"), "{lines:?}");
    // Pre-flight says where the base came from.
    let info = infos(&seen);
    assert!(
        info.iter()
            .any(|t| t.starts_with("env: base from your login shell (login-zsh -l -i)")),
        "{info:?}"
    );
    // No secret value anywhere issei writes: its events, its stderr,
    // its log file.
    assert!(!text.contains(SECRET), "events hold the secret");
    assert!(!errs.contains(SECRET), "stderr holds the secret");
    if let Ok(log) = std::fs::read_to_string(home.join("logs/issei.log")) {
        assert!(!log.contains(SECRET), "the log holds the secret");
    }

    // `issei env diff` names what the launch adds over this (bare)
    // environment and where each comes from; the token masked.
    let out = issei_cmd(&home, Some(&shell))
        .args(["env", "diff", "p", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!stdout.contains(SECRET), "diff shows the secret: {stdout}");
    let rows: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let row = |k: &str| {
        rows.iter()
            .find(|r| r["key"] == k)
            .unwrap_or_else(|| panic!("no {k}: {stdout}"))
            .clone()
    };
    assert_eq!(row("SSL_CERT_FILE")["source"], "shell");
    assert_eq!(row("SSL_CERT_FILE")["change"], "added");
    assert_eq!(row("SSL_CERT_FILE")["value"], "/corp/ca.pem");
    assert_eq!(row("REQUESTS_CA_BUNDLE")["source"], "imported: issei env");
    assert_eq!(row("REQUESTS_CA_BUNDLE")["value"], "/imported/ca.pem");
    assert_eq!(row("CORP_API_TOKEN")["secret"], true);
    assert_eq!(row("CORP_API_TOKEN")["value"], "********");
    assert_eq!(row("VIRTUAL_ENV")["source"], "issei: venv");
}

#[test]
fn a_shell_that_hangs_or_prints_garbage_still_launches_with_issei_s_own() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let root = tmp.path().join("work-repo");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    work_project(&home, &root);
    for (name, body, why) in [
        (
            "hangs",
            "#!/bin/sh\necho 'export SSL_CERT_FILE=/corp/ca.pem'\nsleep 60\n",
            "took over 5 s",
        ),
        (
            "garbage",
            "#!/bin/sh\necho 'SSL_CERT_FILE=/corp/ca.pem garbage'\n",
            "printed no environment",
        ),
    ] {
        let shell = tmp.path().join(name);
        exe(&shell, body);
        let t = Instant::now();
        let (seen, _, errs) = launch(&home, &shell, Duration::from_secs(40));
        let took = t.elapsed();
        assert!(took < Duration::from_secs(25), "{name}: {took:?}");
        let lines = output_lines(&seen);
        assert!(
            lines.iter().any(|l| l == "seen SSL_CERT_FILE=unset"),
            "{name}: the app ran, without the shell's values: {lines:?}\n{errs}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l == "seen REQUESTS_CA_BUNDLE=/imported/ca.pem"),
            "{name}: {lines:?}"
        );
        let info = infos(&seen);
        assert!(
            info.iter()
                .any(|t| t.contains("was not read") && t.contains(why)),
            "{name}: {info:?}"
        );
    }
}
