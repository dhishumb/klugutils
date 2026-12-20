//! The installed shell integration, end to end, with the real binary and a
//! real interactive zsh (`zsh -i` in a pseudo-terminal from
//! `/usr/bin/script`), all under a temporary HOME, ZDOTDIR, state and CA
//! directory. No real dotfile is read or written.
//!
//! - `earwig install --shell-only` adds one block (twice: still one),
//!   `--dry-run` writes nothing, `--status` reports it;
//! - in an open shell, `earwig proxy on` from elsewhere puts the proxy
//!   variables in place at its next prompt, `earwig proxy off` puts the
//!   user's own values back, a stale state file sets nothing;
//! - a shell started while the proxy is on has the variables at once;
//! - `earwig uninstall --shell-only` leaves the rc file byte-identical.
#![cfg(all(feature = "proxy", any(target_os = "macos", target_os = "linux")))]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_earwig");

/// The user's own proxy, which earwig must put back.
const CORP: &str = "http://corp.example:3128";

struct World(PathBuf);

impl World {
    fn new(name: &str) -> World {
        let p = std::env::temp_dir().join(format!("earwig-shellint-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        for d in ["home", "zdot", "state", "ca"] {
            std::fs::create_dir_all(p.join(d)).unwrap();
        }
        World(p.canonicalize().unwrap())
    }
    fn zshrc(&self) -> PathBuf {
        self.0.join("zdot/.zshrc")
    }
    fn state_file(&self) -> PathBuf {
        self.0.join("state/shared-proxy.state")
    }
    fn env(&self, c: &mut Command) {
        c.env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("HOME", self.0.join("home"))
            .env("ZDOTDIR", self.0.join("zdot"))
            .env("EARWIG_STATE_DIR", self.0.join("state"))
            .env("EARWIG_CA_DIR", self.0.join("ca"))
            .env("TERM", "dumb")
            .env("SHELL", "/bin/zsh");
    }
    fn earwig(&self, args: &[&str]) -> Output {
        let mut c = Command::new(BIN);
        self.env(&mut c);
        c.args(args).stdin(Stdio::null()).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let o = self.earwig(args);
        assert!(
            o.status.success(),
            "earwig {args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
    fn zsh(&self) -> Zsh {
        let mut c = Command::new("/usr/bin/script");
        self.env(&mut c);
        if cfg!(target_os = "linux") {
            // util-linux: the command is one string after -c, the file last.
            c.args(["-q", "-c", "/bin/zsh -i", "/dev/null"]);
        } else {
            c.args(["-q", "/dev/null", "/bin/zsh", "-i"]);
        }
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = Arc::new(Mutex::new(String::new()));
        let mut stdout = child.stdout.take().unwrap();
        let sink = Arc::clone(&out);
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        });
        let stdin = child.stdin.take().unwrap();
        Zsh {
            child,
            stdin: Some(stdin),
            out,
            n: 0,
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        // Never leave a background proxy behind.
        let _ = self.earwig(&["proxy", "off"]);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An interactive zsh in a pseudo-terminal.
struct Zsh {
    child: Child,
    stdin: Option<ChildStdin>,
    out: Arc<Mutex<String>>,
    n: u32,
}

impl Zsh {
    /// What the shell has at a new prompt: `HTTPS_PROXY`,
    /// `EARWIG_PROXY_ACTIVE` and `SSL_CERT_FILE`, as `[a][b][c]`. An empty
    /// line first, so a prompt (and its precmd hook) comes before the
    /// command.
    fn vars(&mut self) -> String {
        self.n += 1;
        let tag = format!("R{}", self.n);
        // `R""N` in the echoed input, `RN=` only in the output.
        let line = format!(
            "\nprint -r -- \"R\"\"{}=[${{HTTPS_PROXY-unset}}][${{EARWIG_PROXY_ACTIVE-}}][${{SSL_CERT_FILE-unset}}]\"\n",
            self.n
        );
        self.stdin
            .as_mut()
            .unwrap()
            .write_all(line.as_bytes())
            .unwrap();
        let want = format!("{tag}=[");
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            {
                let out = self.out.lock().unwrap();
                if let Some(at) = out.find(&want) {
                    let rest = &out[at + tag.len() + 1..];
                    let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
                    if rest[..end].ends_with(']') && end < rest.len() {
                        return rest[..end].to_string();
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "no {tag} from zsh; output so far:\n{}",
                self.out.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Zsh {
    fn drop(&mut self) {
        if let Some(mut i) = self.stdin.take() {
            let _ = i.write_all(b"\nexit\n");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // Only what this test started.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn proxy_url(w: &World) -> String {
    let st = std::fs::read_to_string(w.state_file()).unwrap();
    let addr = st
        .lines()
        .find_map(|l| l.strip_prefix("address="))
        .unwrap()
        .to_string();
    format!("http://{addr}")
}

#[test]
fn installed_hook_follows_the_toggle_in_a_real_interactive_zsh() {
    if !Path::new("/bin/zsh").exists() || !Path::new("/usr/bin/script").exists() {
        eprintln!("skipped: no /bin/zsh or /usr/bin/script");
        return;
    }
    let w = World::new("zsh");
    // The user's rc file: their own proxy, no final newline.
    let original =
        format!("# my zshrc\nexport HTTPS_PROXY={CORP}\nexport SSL_CERT_FILE=/etc/my.pem");
    std::fs::write(w.zshrc(), &original).unwrap();

    // Status and dry run change nothing.
    let o = w.earwig(&["install", "--shell-only", "--status"]);
    assert_eq!(o.status.code(), Some(1), "not installed yet");
    let dry = w.ok(&["install", "--shell-only", "--dry-run"]);
    assert!(dry.contains(&w.zshrc().display().to_string()), "{dry}");
    assert!(dry.contains("# >>> earwig shell integration >>>"), "{dry}");
    // The block sources the code file in earwig's state folder; it runs
    // no earwig command.
    let init = w.0.join("state/shell-init.zsh");
    assert!(dry.contains(&format!(". '{}'", init.display())), "{dry}");
    assert!(dry.contains("earwig shell-init zsh --default-on"), "{dry}");
    assert_eq!(std::fs::read_to_string(w.zshrc()).unwrap(), original);
    assert!(!init.exists(), "a dry run writes nothing");

    // Install twice: one block.
    let first = w.ok(&["install", "--shell-only"]);
    assert!(first.contains("added the earwig block to"), "{first}");
    let second = w.ok(&["install", "--shell-only"]);
    assert!(second.contains("already set up"), "{second}");
    let text = std::fs::read_to_string(w.zshrc()).unwrap();
    assert_eq!(
        text.matches("# >>> earwig shell integration >>>").count(),
        1
    );
    assert!(text.starts_with(&original));
    assert!(
        std::fs::read_to_string(&init)
            .unwrap()
            .starts_with("# earwig shell integration for zsh")
    );
    assert_eq!(
        w.earwig(&["install", "--shell-only", "--status"])
            .status
            .code(),
        Some(0)
    );
    let st: serde_json::Value =
        serde_json::from_str(&w.ok(&["install", "--shell-only", "--status", "--json"])).unwrap();
    assert_eq!(st["installed"], true);
    // No ~/.bashrc: bash is left alone.
    assert!(!w.0.join("home/.bashrc").exists());

    // An open shell: the user's values while off.
    let mut sh = w.zsh();
    assert_eq!(sh.vars(), format!("[{CORP}][][/etc/my.pem]"));

    // Toggle on from outside: the next prompt has the proxy.
    let on = w.ok(&["proxy", "on"]);
    assert!(on.contains("HTTPS proxy for shells on"), "{on}");
    let url = proxy_url(&w);
    let bundle = w.0.join("ca/earwig-ca-bundle.pem");
    assert_eq!(
        sh.vars(),
        format!("[{url}][1][{}]", bundle.display()),
        "on: proxy and CA variables at the next prompt"
    );
    // A shell started while it is on has it at once.
    let mut sh2 = w.zsh();
    assert_eq!(sh2.vars(), format!("[{url}][1][{}]", bundle.display()));
    drop(sh2);

    // Off: the user's own values come back, exactly.
    let off = w.ok(&["proxy", "off"]);
    assert!(off.contains("off: stopped"), "{off}");
    assert!(!w.state_file().exists());
    assert_eq!(sh.vars(), format!("[{CORP}][][/etc/my.pem]"));

    // On again, then the proxy dies without cleaning up (stale state):
    // shells fall back to no proxy.
    w.ok(&["proxy", "on"]);
    let url = proxy_url(&w);
    assert_eq!(sh.vars(), format!("[{url}][1][{}]", bundle.display()));
    let st = std::fs::read_to_string(w.state_file()).unwrap();
    let pid: i32 = st
        .lines()
        .find_map(|l| l.strip_prefix("pid="))
        .unwrap()
        .parse()
        .unwrap();
    // SAFETY: the background proxy this test started (`proxy on` above).
    unsafe { libc::kill(pid, libc::SIGKILL) };
    let deadline = Instant::now() + Duration::from_secs(5);
    // SAFETY: signal 0 only checks for existence.
    while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(w.state_file().exists(), "a crash leaves the state file");
    assert_eq!(
        sh.vars(),
        format!("[{CORP}][][/etc/my.pem]"),
        "stale: nothing set"
    );
    assert_eq!(w.earwig(&["proxy", "status"]).status.code(), Some(1));
    drop(sh);

    // Uninstall: byte-identical to the original.
    let un = w.ok(&["uninstall", "--shell-only"]);
    assert!(un.contains("removed the earwig block from"), "{un}");
    assert_eq!(std::fs::read(w.zshrc()).unwrap(), original.as_bytes());
    assert!(!init.exists(), "the code file goes with the block");
    let again = w.ok(&["uninstall", "--shell-only"]);
    assert!(again.contains("no earwig block in"), "{again}");
    assert_eq!(std::fs::read(w.zshrc()).unwrap(), original.as_bytes());
}

#[test]
fn a_symlinked_zshrc_is_edited_through_the_link() {
    let w = World::new("link");
    let real = w.0.join("home/dotfiles-zshrc");
    let original = "alias ll='ls -l'\n";
    std::fs::write(&real, original).unwrap();
    std::os::unix::fs::symlink(&real, w.zshrc()).unwrap();
    let out = w.ok(&["install", "--shell-only"]);
    assert!(out.contains(&real.display().to_string()), "{out}");
    assert!(
        std::fs::symlink_metadata(w.zshrc())
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        std::fs::read_to_string(&real)
            .unwrap()
            .contains("# <<< earwig shell integration <<<")
    );
    w.ok(&["uninstall", "--shell-only"]);
    assert_eq!(std::fs::read_to_string(&real).unwrap(), original);
    assert!(
        std::fs::symlink_metadata(w.zshrc())
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// 0.2.0's block for zsh and `earwig` on PATH, exactly as it wrote it.
const BLOCK_0_2_0: &str = "\n# >>> earwig shell integration >>>\n\
    # Follows earwig's \"HTTPS proxy for my shells\" toggle (the window, or\n\
    # `earwig proxy on|off`) at each prompt. Added by `earwig install`;\n\
    # `earwig uninstall --shell-only` removes this block.\n\
    if command -v earwig >/dev/null 2>&1; then _earwig_init=\"$(earwig shell-init zsh --default-on 2>/dev/null)\" && case \"$_earwig_init\" in '# earwig shell integration'*) eval \"$_earwig_init\" ;; esac; unset _earwig_init; fi\n\
    # <<< earwig shell integration <<<\n";

impl World {
    /// `bin/earwig`, a link to the binary under test, so the block names
    /// `earwig` (found on PATH) as a real install's does.
    fn link_dir(&self) -> PathBuf {
        let d = self.0.join("bin");
        if !d.join("earwig").exists() {
            std::fs::create_dir_all(&d).unwrap();
            std::os::unix::fs::symlink(BIN, d.join("earwig")).unwrap();
        }
        d
    }

    /// The binary under test, run as `bin/earwig` with that folder on PATH.
    fn ok_on_path(&self, args: &[&str]) -> String {
        let dir = self.link_dir();
        let mut c = Command::new(dir.join("earwig"));
        self.env(&mut c);
        c.env(
            "PATH",
            format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", dir.display()),
        );
        let o = c.args(args).stdin(Stdio::null()).output().unwrap();
        assert!(
            o.status.success(),
            "earwig {args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// A stand-in `earwig` that never answers and leaves a mark when run:
    /// its folder (for PATH) and the mark.
    fn hung_earwig(&self) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let d = self.0.join("hung");
        std::fs::create_dir_all(&d).unwrap();
        let mark = self.0.join("hung-ran");
        let f = d.join("earwig");
        std::fs::write(
            &f,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\nexec sleep 60\n",
                mark.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        (d, mark)
    }

    /// `zsh -i -c <cmd>` reading this world's .zshrc, with `path_dir` first
    /// on PATH, in its own process group (killed with all it started once
    /// it returns, or after `limit`): (returned within the limit, how long
    /// it took, stdout).
    fn zsh_start(&self, path_dir: &Path, cmd: &str, limit: Duration) -> (bool, Duration, String) {
        use std::os::unix::process::CommandExt;
        let out = self.0.join("zsh-start.out");
        let mut c = Command::new("/bin/zsh");
        self.env(&mut c);
        c.env(
            "PATH",
            format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", path_dir.display()),
        )
        .args(["-i", "-c", cmd])
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(Stdio::null())
        .process_group(0);
        let start = Instant::now();
        let mut child = c.spawn().unwrap();
        let done = loop {
            if child.try_wait().unwrap().is_some() {
                break true;
            }
            if start.elapsed() > limit {
                break false;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let took = start.elapsed();
        // SAFETY: the process group this test started (process_group(0)).
        unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
        let _ = child.wait();
        (
            done,
            took,
            std::fs::read_to_string(&out).unwrap_or_default(),
        )
    }
}

#[test]
fn a_hung_earwig_never_holds_up_a_new_shell() {
    if !Path::new("/bin/zsh").exists() {
        eprintln!("skipped: no /bin/zsh");
        return;
    }
    let w = World::new("hung");
    std::fs::write(w.zshrc(), "# my zshrc\n").unwrap();
    let out = w.ok_on_path(&["install", "--shell-only"]);
    assert!(out.contains("added the earwig block to"), "{out}");
    let text = std::fs::read_to_string(w.zshrc()).unwrap();
    assert!(text.contains("if command -v earwig "), "{text}");

    // The earwig a new shell finds never answers: the shell starts at once,
    // with the integration loaded, and never ran it.
    let (hung, mark) = w.hung_earwig();
    let probe = "typeset -f _earwig_precmd >/dev/null && print -r -- LOADED";
    let (done, took, out) = w.zsh_start(&hung, probe, Duration::from_secs(20));
    assert!(done, "zsh -i did not return");
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert_eq!(out.trim(), "LOADED");
    assert!(!mark.exists(), "a new shell started earwig");
    let (done, _, _) = w.zsh_start(&hung, "true", Duration::from_secs(20));
    assert!(done && !mark.exists());

    // What this replaces: 0.2.0's block, with the same stand-in, waits on
    // it (the shell is killed after 3 s).
    std::fs::write(w.zshrc(), format!("# my zshrc\n{BLOCK_0_2_0}")).unwrap();
    let (done, _, _) = w.zsh_start(&hung, "true", Duration::from_secs(3));
    assert!(!done, "0.2.0's block waits on earwig");
    assert!(mark.exists());
}

#[test]
fn a_0_2_0_block_is_upgraded_in_place_and_uninstall_restores_the_bytes() {
    let w = World::new("upgrade");
    let original = "# my zshrc\nexport A=1\n";
    let later = "alias ll='ls -l'\n";
    std::fs::write(w.zshrc(), format!("{original}{BLOCK_0_2_0}{later}")).unwrap();
    // Not current: the status says so (exit 1).
    let o = w.earwig(&["install", "--shell-only", "--status"]);
    assert_eq!(o.status.code(), Some(1));
    let out = w.ok_on_path(&["install", "--shell-only"]);
    assert!(out.contains("updated the earwig block in"), "{out}");
    let text = std::fs::read_to_string(w.zshrc()).unwrap();
    assert_eq!(
        text.matches("# >>> earwig shell integration >>>").count(),
        1
    );
    assert!(
        text.starts_with(original) && text.ends_with(later),
        "{text}"
    );
    assert!(!text.contains("_earwig_init"), "{text}");
    let init = w.0.join("state/shell-init.zsh");
    assert!(text.contains(&format!(". '{}'", init.display())), "{text}");
    let again = w.ok_on_path(&["install", "--shell-only"]);
    assert!(again.contains("already set up"), "{again}");
    // Uninstall: the file as it was before 0.2.0 added its block.
    w.ok_on_path(&["uninstall", "--shell-only"]);
    assert_eq!(
        std::fs::read(w.zshrc()).unwrap(),
        format!("{original}{later}").as_bytes()
    );
    assert!(!init.exists());
}
