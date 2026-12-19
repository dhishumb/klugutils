//! A scratch home for one scenario: klugutils' shared scratch folder
//! (`klug_scenario::Scratch`: the temp dir, the environment allowlist,
//! leftover processes) plus every Kludge / Issei path, the test store
//! key, Kludge's config and a server of its own.

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use klug_scenario::{CommandBuilder, ScratchOptions, procs};

use crate::term::{Term, TermOptions};

/// The config every scenario's server reads (`$KLUDGE_CONFIG_PATH`):
/// nothing that reaches the network or does background work a scenario
/// does not ask for. A scenario adds to it with [`Scratch::config`].
pub const BASE_CONFIG: &str = r#"
[ui]
update_check = false
markdown_viewer = ""

[router.embeddings]
backend = "disabled"

[coder]
auto_index = false

[coder.index]
watch_git = false
"#;

/// Kludge's folders: `ksc-<pid>-<n>`, `KLUDGE_SCENARIO_JOBS` /
/// `KLUDGE_SCENARIO_KEEP`, and the server's socket the longest path.
const OPTS: ScratchOptions = ScratchOptions {
    prefix: "ksc",
    env_prefix: "KLUDGE_SCENARIO",
    longest_socket: "run/kludge/server.sock",
};

/// One scenario's home (see the module docs). Dropping it stops its
/// server - on a panic too - then the shared folder kills anything left
/// running from it and removes it (kept when the scenario failed, or
/// with `KLUDGE_SCENARIO_KEEP=1`).
pub struct Scratch {
    pub name: String,
    pub dir: PathBuf,
    bin: PathBuf,
    config: String,
    server_pid: Option<u32>,
    // Last: dropped after `Drop::drop` has stopped the server.
    base: klug_scenario::Scratch,
}

impl Scratch {
    /// A new home for `bin` (the debug-built `kludge`): the shared
    /// folder's `home/`, `klug/`, `run/` (0700), `bin/` (first on
    /// `PATH`, for fakes), plus `issei/`, `models/` and `config.toml`
    /// ([`BASE_CONFIG`]).
    pub fn new(bin: impl Into<PathBuf>, name: &str) -> Scratch {
        let bin = bin.into();
        assert!(
            is_debug_build(&bin),
            "{}: not a debug build of kludge - a release binary ignores the test store key and \
             would ask the Keychain; scenarios run debug builds only",
            bin.display()
        );
        let mut base = klug_scenario::Scratch::new(&OPTS, name);
        for d in ["issei", "models"] {
            std::fs::create_dir_all(base.path(d)).expect("make the scratch dirs");
        }
        let p = |s: &str| base.path(s).display().to_string();
        let vars = [
            ("KLUDGE_DB_PATH", p("klug/kludge.db")),
            ("KLUDGE_CONFIG_PATH", p("config.toml")),
            ("KLUDGE_MODELS_DIR", p("models")),
            ("ISSEI_HOME", p("issei")),
            (
                kludge_storage::key::TEST_KEY_ENV,
                kludge_storage::key::TEST_DB_KEY_HEX.to_string(),
            ),
        ];
        for (k, v) in vars {
            base.set_env(k, &v);
        }
        let me = Scratch {
            name: name.to_string(),
            dir: base.dir.clone(),
            bin,
            config: BASE_CONFIG.to_string(),
            server_pid: None,
            base,
        };
        me.write("config.toml", &me.config);
        me
    }

    /// `<dir>/<rel>`.
    pub fn path(&self, rel: &str) -> PathBuf {
        self.base.path(rel)
    }

    /// Write `<dir>/<rel>`, making its folders.
    pub fn write(&self, rel: &str, text: &str) -> PathBuf {
        self.base.write(rel, text)
    }

    /// A program on the scratch `PATH`: `bin/<name>`, executable.
    pub fn install(&self, name: &str, script: &str) -> PathBuf {
        self.base.install(name, script)
    }

    /// Add `toml` to the server's config (before [`Self::start_server`]).
    pub fn config(&mut self, toml: &str) {
        self.config.push('\n');
        self.config.push_str(toml);
        let text = self.config.clone();
        self.write("config.toml", &text);
    }

    /// Set (or replace) one variable of every process started here.
    pub fn set_env(&mut self, key: &str, value: &str) {
        self.base.set_env(key, value);
    }

    pub fn env(&self) -> &[(String, String)] {
        self.base.env()
    }

    /// `kludge <args>` with no terminal (a CLI verb), in `<dir>/home`;
    /// killed after 60 s.
    pub fn kludge(&self, args: &[&str]) -> Output {
        self.base
            .run(&self.bin, args, None, Duration::from_secs(60))
    }

    /// Another program (`bin <args>`) with this home's environment, no
    /// terminal, in `<dir>/home`; killed after 60 s.
    pub fn run(&self, bin: &Path, args: &[&str]) -> Output {
        self.base.run(bin, args, None, Duration::from_secs(60))
    }

    /// Start this home's server and wait until it answers; remembers its
    /// pid for the stop.
    pub fn start_server(&mut self) {
        let out = self.kludge(&["server", "start"]);
        assert!(
            out.status.success(),
            "[{}] kludge server start: {}\n{}\nserver.log:\n{}",
            self.name,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
            self.server_log()
        );
        let st = self.kludge(&["server", "status", "--json"]);
        let v: serde_json::Value = serde_json::from_slice(&st.stdout).unwrap_or_default();
        self.server_pid = v["server"]["pid"].as_u64().map(|p| p as u32);
        assert!(
            self.server_pid.is_some(),
            "[{}] no server pid in {v}",
            self.name
        );
    }

    pub fn server_pid(&self) -> Option<u32> {
        self.server_pid
    }

    /// The server's log, for a failure message.
    pub fn server_log(&self) -> String {
        let mut out = String::new();
        for rel in ["klug/data/kludge/server.log", "home/.kludge/server.log"] {
            if let Ok(t) = std::fs::read_to_string(self.path(rel)) {
                let tail: Vec<&str> = t.lines().rev().take(40).collect();
                out.push_str(&tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
            }
        }
        out
    }

    /// The command for a client: `kludge <args>` in `cwd` with this
    /// home's environment and nothing else of the caller's.
    pub fn command(&self, args: &[&str], cwd: &Path) -> CommandBuilder {
        self.base.command(&self.bin, args, cwd)
    }

    /// A client in a pty of `rows` x `cols` (a terminal that answers
    /// queries), in `cwd`.
    pub fn client(&self, args: &[&str], cwd: &Path, rows: u16, cols: u16) -> Term {
        self.client_with(
            args,
            cwd,
            &TermOptions {
                rows,
                cols,
                answer_queries: true,
            },
        )
    }

    pub fn client_with(&self, args: &[&str], cwd: &Path, opts: &TermOptions) -> Term {
        Term::spawn(&self.name, self.command(args, cwd), opts)
    }

    /// Stop the server (`kludge server stop`, then SIGKILL after 15 s);
    /// an error says it had to be killed.
    fn stop_server(&mut self) -> Result<(), String> {
        let Some(pid) = self.server_pid.take() else {
            return Ok(());
        };
        let _ = self.kludge(&["server", "stop"]);
        if procs::gone_within(pid, Duration::from_secs(15)) {
            return Ok(());
        }
        procs::signal(pid, libc::SIGKILL);
        Err(format!(
            "server {pid} still running after `kludge server stop`: killed"
        ))
    }

    /// Stop the server and everything started from this home; an error
    /// names what had to be killed. Run by `Drop`; call it at the end of
    /// a scenario to have a leftover fail the scenario.
    pub fn stop(&mut self) -> Result<(), String> {
        let problems: Vec<String> = [self.stop_server(), self.base.stop()]
            .into_iter()
            .filter_map(Result::err)
            .collect();
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; "))
        }
    }

    /// [`Self::stop`], failing the scenario on a leftover.
    #[track_caller]
    pub fn finish(mut self) {
        if let Err(e) = self.stop() {
            panic!("[{}] {e}", self.name);
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // The server first; the shared folder's own drop then kills what
        // is left and removes (or keeps) the folder.
        if let Err(e) = self.stop_server() {
            eprintln!("[{}] cleanup: {e}", self.name);
        }
    }
}

/// Whether `bin` honours `KLUDGE_TEST_DB_KEY`: only a debug build holds
/// that override's error text (`kludge-storage` `key::env_override`,
/// `cfg(debug_assertions)`).
fn is_debug_build(bin: &Path) -> bool {
    klug_scenario::scratch::binary_has(bin, " is not 64 hex digits")
}
