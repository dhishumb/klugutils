//! The generated shell code, run in real shells (`/bin/zsh -f`, and
//! `/bin/bash --norc` when present) with a temporary HOME, ZDOTDIR and
//! state directory and an otherwise empty environment. The hook function
//! is called directly, as a prompt would.

use std::collections::BTreeMap;
use std::fs;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use super::shared::{STATE_FILE, SharedProxyState};
use super::shell::{HOOK, Shell, ShellInitOptions, shell_init};
use super::{ENV_SPEC, env_vars};

struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "earwig-shell-test-{}-{name}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p.canonicalize().unwrap())
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn shells() -> Vec<Shell> {
    let mut v = Vec::new();
    for (path, s) in [("/bin/zsh", Shell::Zsh), ("/bin/bash", Shell::Bash)] {
        if Path::new(path).exists() {
            v.push(s);
        }
    }
    assert!(
        v.contains(&Shell::Zsh) || !cfg!(target_os = "macos"),
        "macOS has /bin/zsh"
    );
    v
}

/// A temporary world: HOME, a state dir, CA files (in a path with a
/// space, like Application Support) and prepared state files to copy in.
struct World {
    tmp: Tmp,
    state_dir: PathBuf,
    ca: PathBuf,
    bundle: PathBuf,
    /// Listening, so the port check passes.
    listener: TcpListener,
    addr: SocketAddr,
}

impl World {
    fn new(name: &str) -> World {
        let tmp = Tmp::new(name);
        let state_dir = tmp.0.join("state");
        fs::create_dir_all(&state_dir).unwrap();
        let ca_dir = tmp.0.join("Application Support/earwig/ca");
        fs::create_dir_all(&ca_dir).unwrap();
        let ca = ca_dir.join("earwig-ca.pem");
        let bundle = ca_dir.join("earwig-ca-bundle.pem");
        fs::write(&ca, "ca").unwrap();
        fs::write(&bundle, "bundle").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        World {
            tmp,
            state_dir,
            ca,
            bundle,
            listener,
            addr,
        }
    }

    /// A state file for a live proxy (this test process is the "owner").
    fn live(&self) -> String {
        SharedProxyState::new(
            self.addr,
            std::process::id(),
            &self.ca,
            &self.bundle,
            "test",
        )
        .to_text()
        .unwrap()
    }

    /// Write a prepared state file `name` (copied in by scripts).
    fn prepare(&self, name: &str, text: &str) -> PathBuf {
        let p = self.tmp.0.join(name);
        fs::write(&p, text).unwrap();
        p
    }

    fn state_file(&self) -> PathBuf {
        self.state_dir.join(STATE_FILE)
    }

    fn init(&self, shell: Shell, default_on: bool) -> String {
        shell_init(
            shell,
            &ShellInitOptions {
                default_on,
                // The variable overrides it; point the default elsewhere
                // to prove the variable is honoured.
                state_dir: Some(self.tmp.0.join("not-the-state-dir")),
                earwig: None,
            },
        )
    }

    /// Run `script` after `eval`-ing the init code, in `shell` with an
    /// empty environment apart from HOME, ZDOTDIR, PATH, the state dir
    /// and `extra`.
    fn run(&self, shell: Shell, default_on: bool, script: &str, extra: &[(&str, &str)]) -> Out {
        let show = match shell {
            Shell::Zsh => {
                r#"show() { local n x; for n in "$@"; do if (( ${+parameters[$n]} )); then [[ ${parameters[$n]} == *export* ]] && x=x || x=-; print -r -- "$n=[${(P)n}] $x"; else print -r -- "$n=<unset>"; fi; done; }"#
            }
            _ => {
                r#"show() { local n d f x; for n in "$@"; do if [ -n "${!n+x}" ]; then d=$(declare -p "$n"); f=${d#declare -}; f=${f%% *}; case $f in *x*) x=x;; *) x=-;; esac; printf '%s\n' "$n=[${!n}] $x"; else printf '%s\n' "$n=<unset>"; fi; done; }"#
            }
        };
        let full = format!(
            "eval \"$EARWIG_TEST_INIT\" || exit 9\n{show}\nST=\"$EARWIG_STATE_DIR/{STATE_FILE}\"\n{script}\n"
        );
        let mut cmd = match shell {
            Shell::Zsh => {
                let mut c = Command::new("/bin/zsh");
                c.arg("-f");
                c
            }
            _ => {
                let mut c = Command::new("/bin/bash");
                c.args(["--norc", "--noprofile"]);
                c
            }
        };
        let out = cmd
            .arg("-c")
            .arg(&full)
            .env_clear()
            .env("HOME", &self.tmp.0)
            .env("ZDOTDIR", &self.tmp.0)
            .env("PATH", "/usr/bin:/bin")
            .env("EARWIG_STATE_DIR", &self.state_dir)
            .env("EARWIG_TEST_INIT", self.init(shell, default_on))
            .env("T", &self.tmp.0)
            .envs(extra.iter().copied())
            .current_dir(&self.tmp.0)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            out.status.success(),
            "{shell:?} failed ({:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
            out.status
        );
        Out { stdout, stderr }
    }
}

struct Out {
    stdout: String,
    stderr: String,
}

/// What `show` printed for one variable: value and exported, or unset.
type Var = Option<(String, bool)>;

impl Out {
    /// The `show` output of section `i` (sections are split by `---`).
    fn vars(&self, i: usize) -> BTreeMap<String, Var> {
        let sec = self.stdout.split("---\n").nth(i).unwrap_or_else(|| {
            panic!(
                "no section {i} in:\n{}\nstderr:\n{}",
                self.stdout, self.stderr
            )
        });
        let mut m = BTreeMap::new();
        for line in sec.lines() {
            let Some((name, rest)) = line.split_once('=') else {
                continue;
            };
            if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            if rest == "<unset>" {
                m.insert(name.to_string(), None);
            } else if let Some(r) = rest.strip_prefix('[')
                && let Some((v, flag)) = r.rsplit_once("] ")
            {
                m.insert(name.to_string(), Some((v.to_string(), flag == "x")));
            }
        }
        m
    }
}

fn names() -> String {
    ENV_SPEC
        .iter()
        .map(|(n, _)| *n)
        .chain(["EARWIG_PROXY_ACTIVE", "_EARWIG_SAVED", "_EARWIG_SAVEDX"])
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every earwig variable exported with the value `env_vars` gives.
fn assert_applied(w: &World, vars: &BTreeMap<String, Var>, shell: Shell) {
    for (k, v) in env_vars(w.addr, &w.ca, &w.bundle) {
        assert_eq!(
            vars.get(&k),
            Some(&Some((v.clone(), true))),
            "{shell:?}: {k} should be exported as {v:?}: {vars:#?}"
        );
    }
    assert_eq!(
        vars.get("EARWIG_PROXY_ACTIVE"),
        Some(&Some(("1".into(), true)))
    );
}

fn assert_clean(vars: &BTreeMap<String, Var>, shell: Shell) {
    for (k, _) in ENV_SPEC {
        assert_eq!(
            vars.get(*k),
            Some(&None),
            "{shell:?}: {k} left behind: {vars:#?}"
        );
    }
    for k in ["EARWIG_PROXY_ACTIVE", "_EARWIG_SAVED", "_EARWIG_SAVEDX"] {
        assert_eq!(vars.get(k), Some(&None), "{shell:?}: {k} left behind");
    }
}

#[test]
fn generated_code_is_valid_shell_and_covers_env_vars() {
    let w = World::new("syntax");
    for shell in shells() {
        for default_on in [false, true] {
            let code = w.init(shell, default_on);
            // Every variable `env_vars` sets, from the same table.
            let all: Vec<&str> = ENV_SPEC.iter().map(|(n, _)| *n).collect();
            assert!(code.contains(&format!("_earwig_names=({})", all.join(" "))));
            assert!(code.contains(HOOK) && code.contains("earwig-proxy()"));
            for ph in [
                "@VERSION@",
                "@SETUP@",
                "@RC@",
                "@DEFAULT_NOTE@",
                "@STATE_FILE@",
                "@NAMES@",
                "@VALUE_CASES@",
                "@DEFAULT_ON@",
                "@STATE_DIR@",
            ] {
                assert!(!code.contains(ph), "{ph} left in: {code}");
            }
            let f = w
                .tmp
                .0
                .join(format!("init-{}-{default_on}.sh", shell.name()));
            fs::write(&f, &code).unwrap();
            let bin = match shell {
                Shell::Zsh => "/bin/zsh",
                _ => "/bin/bash",
            };
            let out = Command::new(bin).arg("-n").arg(&f).output().unwrap();
            assert!(
                out.status.success(),
                "{bin} -n: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        // zsh: the hook is added with add-zsh-hook, not by replacing precmd.
        if shell == Shell::Zsh {
            let code = w.init(shell, false);
            assert!(code.contains("add-zsh-hook precmd _earwig_precmd"));
            assert!(!code.contains("\nprecmd()"));
        }
    }
}

#[test]
fn off_by_default_then_on_exports_exactly_env_vars() {
    let w = World::new("on");
    fs::write(w.state_file(), w.live()).unwrap();
    for shell in shells() {
        let n = names();
        let out = w.run(
            shell,
            false,
            &format!(
                "{HOOK}; show {n}; echo ---; earwig-proxy on; show {n}; echo ---; \
                 /usr/bin/printenv HTTPS_PROXY; /usr/bin/printenv SSL_CERT_FILE; earwig-proxy status"
            ),
            &[],
        );
        assert_clean(&out.vars(0), shell);
        assert_applied(&w, &out.vars(1), shell);
        assert!(out.stdout.contains("earwig-proxy: on. Commands started"));
        // Children see them.
        let tail = out.stdout.split("---\n").nth(2).unwrap();
        assert!(tail.contains(&format!("http://{}\n", w.addr)), "{tail}");
        assert!(tail.contains(&format!("{}\n", w.bundle.display())));
        assert!(tail.contains("this shell: on") && tail.contains("proxy: running on"));
    }
}

/// The user's own values: exported, exported-empty, not exported, unset,
/// and one equal to earwig's.
const USER_SETUP: &str = "export HTTPS_PROXY=http://corp.example:3128; export NO_PROXY=; \
     https_proxy='mine with spaces'; unset SSL_CERT_FILE; export NODE_USE_ENV_PROXY=1; \
     typeset ALL_PROXY=; ";

#[test]
fn stopping_restores_the_users_values_exactly() {
    let w = World::new("restore");
    let live = w.prepare("live.state", &w.live());
    for shell in shells() {
        let n = names();
        let out = w.run(
            shell,
            false,
            &format!(
                "{USER_SETUP} show {n}; echo ---; /bin/cp \"$LIVE\" \"$ST\"; earwig-proxy on >/dev/null; \
                 show {n}; echo ---; /bin/rm \"$ST\"; {HOOK}; show {n} _EARWIG_O_HTTPS_PROXY _EARWIG_A_URL"
            ),
            &[("LIVE", live.to_str().unwrap())],
        );
        let before = out.vars(0);
        assert_eq!(
            before.get("HTTPS_PROXY"),
            Some(&Some(("http://corp.example:3128".into(), true)))
        );
        assert_eq!(before.get("NO_PROXY"), Some(&Some((String::new(), true))));
        assert_eq!(
            before.get("https_proxy"),
            Some(&Some(("mine with spaces".into(), false)))
        );
        assert_eq!(before.get("ALL_PROXY"), Some(&Some((String::new(), false))));
        assert_applied(&w, &out.vars(1), shell);
        let after = out.vars(2);
        for (k, _) in ENV_SPEC {
            assert_eq!(after.get(*k), before.get(*k), "{shell:?}: {k} not restored");
        }
        for k in [
            "EARWIG_PROXY_ACTIVE",
            "_EARWIG_SAVED",
            "_EARWIG_SAVEDX",
            "_EARWIG_O_HTTPS_PROXY",
            "_EARWIG_A_URL",
        ] {
            assert_eq!(after.get(k), Some(&None), "{shell:?}: {k} left behind");
        }
    }
}

#[test]
fn off_restores_and_a_value_changed_meanwhile_is_kept() {
    let w = World::new("off");
    fs::write(w.state_file(), w.live()).unwrap();
    for shell in shells() {
        let n = names();
        let out = w.run(
            shell,
            false,
            &format!(
                "{USER_SETUP} show {n}; echo ---; earwig-proxy on >/dev/null; earwig-proxy off; \
                 show {n}; echo ---; earwig-proxy on >/dev/null; export GIT_SSL_CAINFO=/my/own.pem; \
                 earwig-proxy off >/dev/null; show {n}; echo ---; earwig-proxy status"
            ),
            &[],
        );
        let before = out.vars(0);
        let after_off = out.vars(1);
        for (k, _) in ENV_SPEC {
            assert_eq!(
                after_off.get(*k),
                before.get(*k),
                "{shell:?}: {k} after off"
            );
        }
        assert!(out.stdout.contains("earwig-proxy: off."));
        let changed = out.vars(2);
        assert_eq!(
            changed.get("GIT_SSL_CAINFO"),
            Some(&Some(("/my/own.pem".into(), true))),
            "{shell:?}: the user's later value must stay"
        );
        assert_eq!(changed.get("HTTPS_PROXY"), before.get("HTTPS_PROXY"));
        assert_eq!(changed.get("SSL_CERT_FILE"), Some(&None));
        let status = out.stdout.split("---\n").nth(3).unwrap();
        assert!(status.contains("this shell: off") && status.contains("proxy: running on"));
        // Off stays off: the next prompt changes nothing.
        assert!(status.contains("variables: not set by earwig"));
    }
}

#[test]
fn a_stale_or_closed_proxy_is_treated_as_down() {
    let w = World::new("stale");
    let live = w.prepare("live.state", &w.live());
    let mut c = Command::new("/usr/bin/true").spawn().unwrap();
    let dead_pid = c.id();
    c.wait().unwrap();
    let dead = w.prepare(
        "dead.state",
        &SharedProxyState::new(w.addr, dead_pid, &w.ca, &w.bundle, "")
            .to_text()
            .unwrap(),
    );
    // Alive owner (this process), but nothing accepts on the port.
    let closed_addr = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let closed = w.prepare(
        "closed.state",
        &SharedProxyState::new(closed_addr, std::process::id(), &w.ca, &w.bundle, "")
            .to_text()
            .unwrap(),
    );
    for shell in shells() {
        let n = names();
        let out = w.run(
            shell,
            false,
            &format!(
                "/bin/cp \"$DEAD\" \"$ST\"; earwig-proxy on; show {n}; echo ---; \
                 /bin/cp \"$CLOSED\" \"$ST\"; {HOOK}; show {n}; echo ---; \
                 /bin/cp \"$LIVE\" \"$ST\"; {HOOK}; show {n}; echo ---; \
                 /bin/cp \"$DEAD\" \"$ST\"; {HOOK}; show {n}; echo ---; earwig-proxy status"
            ),
            &[
                ("DEAD", dead.to_str().unwrap()),
                ("CLOSED", closed.to_str().unwrap()),
                ("LIVE", live.to_str().unwrap()),
            ],
        );
        assert!(out.stdout.contains("No earwig proxy is running"));
        assert_clean(&out.vars(0), shell);
        assert_clean(&out.vars(1), shell);
        assert_applied(&w, &out.vars(2), shell);
        // The owner died while this shell followed it: let go.
        assert_clean(&out.vars(3), shell);
        assert!(
            out.stdout
                .contains("proxy: not running (stale state file; ignored)")
        );
    }
    drop(w.listener);
}

#[test]
fn a_tampered_state_file_exports_nothing_and_runs_nothing() {
    let w = World::new("tamper");
    let live = w.live();
    let pwned = w.tmp.0.join("PWNED");
    let p = pwned.display().to_string();
    let addr = w.addr.to_string();
    let ca = w.ca.display().to_string();
    let link_target = w.prepare("target.state", &live);
    let cases: Vec<(&str, String)> = vec![
        (
            "remote address",
            live.replace(&addr, &format!("10.0.0.1:{}", w.addr.port())),
        ),
        (
            "any address",
            live.replace(&addr, &format!("0.0.0.0:{}", w.addr.port())),
        ),
        (
            "hostname",
            live.replace(&addr, &format!("example.com:{}", w.addr.port())),
        ),
        (
            "substitution in address",
            live.replace(&addr, &format!("127.0.0.1:$(touch {p})")),
        ),
        (
            "backticks in address",
            live.replace(&addr, &format!("127.0.0.1:`touch {p}`")),
        ),
        (
            "relative CA",
            live.replace(&format!("ca_cert={ca}"), "ca_cert=earwig-ca.pem"),
        ),
        (
            "substitution in CA",
            live.replace(
                &format!("ca_cert={ca}"),
                &format!("ca_cert={ca}$(touch {p})"),
            ),
        ),
        (
            "backticks in CA",
            live.replace(
                &format!("ca_cert={ca}"),
                &format!("ca_cert={ca}`touch {p}`"),
            ),
        ),
        (
            "semicolon in CA",
            live.replace(&format!("ca_cert={ca}"), &format!("ca_cert={ca};touch {p}")),
        ),
        (
            "quote in CA",
            live.replace(
                &format!("ca_cert={ca}"),
                &format!("ca_cert={ca}\"; touch {p}; \""),
            ),
        ),
        ("schema 2", live.replace("schema=1", "schema=2")),
        (
            "pid not a number",
            live.replace(
                &format!("pid={}", std::process::id()),
                &format!("pid=$(touch {p})"),
            ),
        ),
        ("not key=value", format!("{live}touch {p}\n")),
    ];
    for shell in shells() {
        for (what, text) in &cases {
            assert_ne!(text, &live, "{what}: no change");
            let f = w.prepare("bad.state", text);
            let out = w.run(
                shell,
                false,
                &format!(
                    "/bin/cp \"$BAD\" \"$ST\"; earwig-proxy on >/dev/null; {HOOK}; show {}; \
                     echo ---; earwig-proxy status; [ -e \"$T/PWNED\" ] && echo PWNED; true",
                    names()
                ),
                &[("BAD", f.to_str().unwrap())],
            );
            assert_clean(&out.vars(0), shell);
            assert!(
                out.stdout.contains("the state file is not valid"),
                "{shell:?} {what}: {}",
                out.stdout
            );
            assert!(
                !out.stdout.contains("PWNED") && !pwned.exists(),
                "{shell:?} {what}: ran code"
            );
        }
        // A symlink to a valid file is refused too.
        let out = w.run(
            shell,
            false,
            &format!(
                "/bin/ln -sf \"$TARGET\" \"$ST\"; earwig-proxy on >/dev/null; show {}; /bin/rm -f \"$ST\"",
                names()
            ),
            &[("TARGET", link_target.to_str().unwrap())],
        );
        assert_clean(&out.vars(0), shell);
        // Unknown keys are data: ignored, never run.
        let f = w.prepare("extra.state", &format!("{live}later=$(touch {p})\n"));
        let out = w.run(
            shell,
            false,
            &format!(
                "/bin/cp \"$EXTRA\" \"$ST\"; earwig-proxy on >/dev/null; show {}",
                names()
            ),
            &[("EXTRA", f.to_str().unwrap())],
        );
        assert_applied(&w, &out.vars(0), shell);
        assert!(!pwned.exists());
    }
}

#[test]
fn default_on_follows_without_earwig_proxy_on() {
    let w = World::new("default-on");
    fs::write(w.state_file(), w.live()).unwrap();
    for shell in shells() {
        let n = names();
        let out = w.run(shell, true, &format!("{HOOK}; show {n}"), &[]);
        assert_applied(&w, &out.vars(0), shell);
        let code = w.init(shell, true);
        assert!(code.contains("ON in every new shell (--default-on)"));
    }
}

#[test]
fn the_hook_needs_no_commands_and_follows_a_new_proxy() {
    let w = World::new("builtins");
    let live = w.prepare("live.state", &w.live());
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let other_addr = other.local_addr().unwrap();
    let live2 = w.prepare(
        "live2.state",
        &SharedProxyState::new(other_addr, std::process::id(), &w.ca, &w.bundle, "")
            .to_text()
            .unwrap(),
    );
    for shell in shells() {
        let n = names();
        // After the first check, prompts run with no PATH: only builtins.
        let out = w.run(
            shell,
            false,
            &format!(
                "{USER_SETUP} /bin/cp \"$LIVE\" \"$ST\"; earwig-proxy on >/dev/null; \
                 /bin/cp \"$LIVE2\" \"$ST\"; {HOOK}; P=$PATH; PATH=/nonexistent; {HOOK}; {HOOK}; \
                 show {n}; echo ---; /bin/rm \"$ST\"; {HOOK}; PATH=$P; show {n}"
            ),
            &[
                ("LIVE", live.to_str().unwrap()),
                ("LIVE2", live2.to_str().unwrap()),
            ],
        );
        assert!(
            !out.stderr.contains("not found"),
            "{shell:?}: {}",
            out.stderr
        );
        let v = out.vars(0);
        assert_eq!(
            v.get("HTTPS_PROXY"),
            Some(&Some((format!("http://{other_addr}"), true))),
            "{shell:?} follows the new proxy"
        );
        let after = out.vars(1);
        assert_eq!(
            after.get("HTTPS_PROXY"),
            Some(&Some(("http://corp.example:3128".into(), true))),
            "{shell:?}: the user's value survives a proxy switch"
        );
        assert_eq!(after.get("SSL_CERT_FILE"), Some(&None));
    }
}

#[test]
fn a_nested_shell_inherits_following_and_cleans_up() {
    let w = World::new("nested");
    fs::write(w.state_file(), w.live()).unwrap();
    for shell in shells() {
        let n = names();
        let bin = match shell {
            Shell::Zsh => "/bin/zsh -f",
            _ => "/bin/bash --norc --noprofile",
        };
        let show_def = match shell {
            Shell::Zsh => {
                r#"show() { local n x; for n in "$@"; do if (( ${+parameters[$n]} )); then [[ ${parameters[$n]} == *export* ]] && x=x || x=-; print -r -- "$n=[${(P)n}] $x"; else print -r -- "$n=<unset>"; fi; done; }"#
            }
            _ => {
                r#"show() { local n d f x; for n in "$@"; do if [ -n "${!n+x}" ]; then d=$(declare -p "$n"); f=${d#declare -}; f=${f%% *}; case $f in *x*) x=x;; *) x=-;; esac; printf '%s\n' "$n=[${!n}] $x"; else printf '%s\n' "$n=<unset>"; fi; done; }"#
            }
        };
        fs::write(w.tmp.0.join("show.sh"), show_def).unwrap();
        let out = w.run(
            shell,
            false,
            &format!(
                "export HTTPS_PROXY=http://corp.example:3128; https_proxy=local-only; earwig-proxy on >/dev/null; \
                 {bin} -c 'eval \"$EARWIG_TEST_INIT\"; . \"$T/show.sh\"; earwig-proxy status; /bin/rm \"$EARWIG_STATE_DIR/{STATE_FILE}\"; {HOOK}; echo ---; show {n}'"
            ),
            &[],
        );
        assert!(
            out.stdout.contains("this shell: on"),
            "{shell:?}: {}",
            out.stdout
        );
        let v = out.vars(1);
        assert_eq!(
            v.get("HTTPS_PROXY"),
            Some(&Some(("http://corp.example:3128".into(), true))),
            "{shell:?}: the parent's exported value comes back"
        );
        // Not exported by the parent, so the child never had it.
        assert_eq!(v.get("https_proxy"), Some(&None));
        assert_eq!(v.get("SSL_CERT_FILE"), Some(&None));
        assert_eq!(v.get("EARWIG_PROXY_ACTIVE"), Some(&None));
        fs::write(w.state_file(), w.live()).unwrap();
    }
}
