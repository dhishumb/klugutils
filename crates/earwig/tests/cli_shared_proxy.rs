//! The CLI around the shared proxy, run as the real binary with temporary
//! state and CA directories (`EARWIG_STATE_DIR`, `EARWIG_CA_DIR`):
//! `earwig proxy` (writes the state file), `--status [--json]`, a second
//! start, Ctrl-C, `--stop`, stale files, and `earwig shell-init`.
#![cfg(feature = "proxy")]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_earwig");

struct Dirs(PathBuf);

impl Dirs {
    fn new(name: &str) -> Dirs {
        let p = std::env::temp_dir().join(format!("earwig-cli-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dirs(p)
    }
    fn state(&self) -> PathBuf {
        self.0.join("state")
    }
    fn state_file(&self) -> PathBuf {
        self.state().join("shared-proxy.state")
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env("EARWIG_STATE_DIR", self.state())
            .env("EARWIG_CA_DIR", self.0.join("ca"))
            // The shell-integration lines read rc files: a temporary home.
            .env("HOME", self.0.join("home"))
            .env_remove("ZDOTDIR")
            .stdin(Stdio::null());
        c
    }
    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }
    /// Start `earwig proxy` and wait until the state file names it.
    fn start(&self) -> Proc {
        let child = self
            .cmd(&["proxy"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let p = Proc(child);
        assert!(
            wait(|| std::fs::read_to_string(self.state_file())
                .is_ok_and(|t| t.contains(&format!("\npid={pid}\n")))),
            "earwig proxy wrote no state file"
        );
        p
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn wait(mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stdout)))
}

/// A started `earwig proxy`, killed if a test fails before it ends.
struct Proc(Child);

impl Proc {
    fn id(&self) -> u32 {
        self.0.id()
    }
    fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.kill();
    }
}

fn exited(p: &mut Proc) -> bool {
    wait(|| matches!(p.0.try_wait(), Ok(Some(_))))
}

#[test]
fn proxy_status_start_twice_interrupt_and_stop() {
    let d = Dirs::new("lifecycle");
    let o = d.run(&["proxy", "--status"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("no shared earwig proxy is running"));
    let o = d.run(&["proxy", "--status", "--json"]);
    assert_eq!(json(&o)["state"], "not_running");

    let mut child = d.start();
    let o = d.run(&["proxy", "--status", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v = json(&o);
    assert_eq!(v["state"], "running");
    assert_eq!(v["pid"], child.id());
    assert_eq!(v["owner"], "earwig proxy");
    assert!(v["address"].as_str().unwrap().starts_with("127.0.0.1:"));
    let human = d.run(&["proxy", "--status"]);
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(
        text.contains("running on 127.0.0.1:")
            && text.contains("shell integration: not installed (`earwig install --shell-only`"),
        "{text}"
    );

    // One at a time.
    let o = d.run(&["proxy", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        json(&o)["error"]
            .as_str()
            .unwrap()
            .contains("already running")
    );

    // Ctrl-C stops cleanly: the state file goes away.
    // SAFETY: signalling the child this test started.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
    assert!(exited(&mut child), "earwig proxy did not stop on SIGINT");
    assert!(!d.state_file().exists(), "SIGINT left the state file");

    // --stop (= `proxy off`) asks the owner to stop and waits for it.
    let mut child = d.start();
    let o = d.run(&["proxy", "--stop", "--json"]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stdout)
    );
    assert_eq!(json(&o)["stopped"], true);
    assert!(exited(&mut child));
    assert!(!d.state_file().exists());
    let o = d.run(&["proxy", "--stop"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("already off"));
}

#[test]
fn a_stale_state_file_reads_as_not_running_and_stop_removes_it() {
    let d = Dirs::new("stale");
    let mut child = d.start();
    let addr = json(&d.run(&["proxy", "--status", "--json"]))["address"]
        .as_str()
        .unwrap()
        .to_string();
    // A crash: no chance to clean up.
    child.kill();
    assert!(d.state_file().exists());
    let o = d.run(&["proxy", "--status", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    let v = json(&o);
    assert_eq!(v["state"], "stale");
    assert_eq!(v["address"], addr);
    let o = d.run(&["proxy", "--stop", "--json"]);
    assert_eq!(json(&o)["removed_stale"], true);
    assert!(!d.state_file().exists());
    // A stale file does not block a new start either.
    let mut child = d.start();
    child.kill();
    let mut again = d.start();
    let o = d.run(&["proxy", "--stop"]);
    assert!(o.status.success());
    assert!(exited(&mut again));
}

#[test]
fn shell_init_prints_code_for_zsh_and_bash() {
    let d = Dirs::new("init");
    for shell in ["zsh", "bash"] {
        let o = d.run(&["shell-init", shell]);
        assert!(o.status.success());
        let code = String::from_utf8_lossy(&o.stdout);
        assert!(code.contains("earwig-proxy()") && code.contains("_earwig_precmd"));
        // Off by default; the state dir it was generated with is the default.
        assert!(code.contains("off in every new shell"));
        assert!(code.contains(&format!("'{}'", d.state().display())));
        let on = d.run(&["shell-init", shell, "--default-on"]);
        assert!(String::from_utf8_lossy(&on.stdout).contains("--default-on"));
        let j = json(&d.run(&["shell-init", shell, "--json"]));
        assert_eq!(j["shell"], shell);
        assert!(
            j["setup_line"]
                .as_str()
                .unwrap()
                .ends_with(&format!("shell-init {shell})\""))
        );
        assert_eq!(j["code"].as_str().unwrap(), code);
    }
    // The generated zsh code is valid and defines the command.
    if Path::new("/bin/zsh").exists() {
        let o = Command::new("/bin/zsh")
            .args(["-f", "-c", "eval \"$($EARWIG shell-init zsh)\" && whence -w earwig-proxy && earwig-proxy status"])
            .env("EARWIG", BIN)
            .env("EARWIG_STATE_DIR", d.state())
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(
            o.status.success(),
            "{out}{}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(out.contains("earwig-proxy: function") && out.contains("this shell: off"));
    }
}
