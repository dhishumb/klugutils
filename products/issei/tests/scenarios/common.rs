//! What every scenario starts from: a scratch home for the debug-built
//! issei (klugutils' `shared/klug-scenario` folder plus Issei's store,
//! the test key and the cargo-only variables), a work-shaped fixture
//! project onboarded through the CLI, and ways to drive it: CLI calls,
//! a headless launch, the TUI in a pty.

#![allow(dead_code)]

pub use klug_scenario::keys::*;
pub use klug_scenario::{Term, TermOptions, ms, poll_until, procs, secs, wait_for};

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Output, Stdio};
use std::time::Duration;

use klug_scenario::{Scratch, ScratchOptions};
use serde_json::Value;

/// How long a first frame may take: a debug build, a fresh store, a
/// loaded machine (several scenarios at once).
pub const START: Duration = Duration::from_secs(30);
/// How long a reaction to a key, or an app's start, may take.
pub const REACT: Duration = Duration::from_secs(15);

/// The secrets of the fixture's `.env`: never on a screen, in argv or in
/// an events file.
pub const TOKEN: &str = "tok-scenario-secret-4711";
pub const PASSWORD: &str = "pw-scenario-secret-0815";

/// The `.env` the project had before any run: odd on purpose (a comment,
/// no final newline), so "restored" means byte for byte.
pub const DOTENV: &str = "# acme's own\nAPI_TOKEN=tok-scenario-secret-4711\nDB_PASSWORD=pw-scenario-secret-0815\nLOG_LEVEL=debug";

const OPTS: ScratchOptions = ScratchOptions {
    prefix: "isc",
    env_prefix: "ISSEI_SCENARIO",
    longest_socket: "issei/issei.db-journal",
};

/// The binary under test: the `issei` this test binary was built with,
/// or `$ISSEI_SCENARIO_BIN` - an older build, to show a new scenario
/// fails before its fix (`docs/TESTING.md`). Debug builds only.
pub fn bin() -> PathBuf {
    let b = std::env::var_os("ISSEI_SCENARIO_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_issei")));
    // Only a debug build honours `ISSEI_TEST_KEY` (`db::key::test_key`,
    // `cfg(debug_assertions)`); a release build would key a scratch
    // store from the Keychain. Its symbol is in a debug binary only
    // (release is stripped).
    assert!(
        klug_scenario::scratch::binary_has(&b, "2db3key8test_key"),
        "{}: not a debug build of issei - a release binary ignores the test store key and \
         would ask the Keychain; scenarios run debug builds only",
        b.display()
    );
    b
}

/// A variable cargo gives every test (`.cargo/config.toml`), else its
/// fallback (the test binary run by hand).
fn cargo_var(key: &str, fallback: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| fallback.to_string())
}

/// One scenario's home: the scratch folder, `issei/` its store
/// (`ISSEI_HOME`), `bin/uv` a stand-in for uv.
pub struct Home {
    pub s: Scratch,
    pub bin: PathBuf,
}

impl Home {
    pub fn new(name: &str) -> Home {
        let bin = bin();
        let mut s = Scratch::new(&OPTS, name);
        std::fs::create_dir_all(s.path("issei")).unwrap();
        let issei_home = s.path("issei").display().to_string();
        let recovery = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/recovery.pub")
            .display()
            .to_string();
        let vars = [
            ("ISSEI_HOME", issei_home),
            (
                "ISSEI_TEST_KEY",
                cargo_var(
                    "ISSEI_TEST_KEY",
                    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                ),
            ),
            (
                "ISSEI_KLUDGE_COMMAND",
                cargo_var("ISSEI_KLUDGE_COMMAND", "issei-no-kludge-under-cargo"),
            ),
            (
                "ISSEI_GH_COMMAND",
                cargo_var("ISSEI_GH_COMMAND", "issei-no-gh-under-cargo"),
            ),
            (
                "DHISHUMB_RECOVERY_PUB",
                cargo_var("DHISHUMB_RECOVERY_PUB", &recovery),
            ),
            // Empty = unset: the fixture's venv is the one found.
            ("UV_PROJECT_ENVIRONMENT", String::new()),
            // Empty = off: no scenario reads a login shell unless it is
            // about that (then it sets a fixture shell).
            ("ISSEI_LOGIN_SHELL", String::new()),
        ];
        for (k, v) in vars {
            s.set_env(k, &v);
        }
        // `uv run [--flags] <cmd...>` runs `<cmd...>` (the venv's bin is
        // first on PATH under a launch): a work project's commands as
        // detected, without uv. Like uv it stays the parent of what it
        // runs (no exec), so the app's group is led by `uv`, the program
        // issei journaled - what `issei restore` checks before a signal.
        s.install(
            "uv",
            "#!/bin/sh\n# stand-in uv for issei scenarios\n[ \"$1\" = run ] && shift\n\
             while [ $# -gt 0 ]; do case \"$1\" in --with) shift 2 ;; --*) shift ;; *) break ;; esac; done\n\
             \"$@\"\nexit $?\n",
        );
        Home { s, bin }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.s.path(rel)
    }

    /// `issei <args>` with no terminal, in `home/`; 60 s cap.
    pub fn issei(&self, args: &[&str]) -> Output {
        self.s.run(&self.bin, args, None, secs(60))
    }

    /// `issei <args>` with `stdin`.
    pub fn issei_stdin(&self, args: &[&str], stdin: &str) -> Output {
        self.s
            .run(&self.bin, args, Some(stdin.as_bytes()), secs(60))
    }

    /// `issei <args>`, which must succeed: its stdout.
    #[track_caller]
    pub fn ok(&self, args: &[&str]) -> String {
        let out = self.issei(args);
        assert!(
            out.status.success(),
            "[{}] issei {args:?}: {}\n{}",
            self.s.name,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// The TUI in a pty of `rows` x `cols` (a terminal that answers
    /// queries), in `home/`.
    pub fn tui(&self, rows: u16, cols: u16) -> Term {
        self.s.term(
            &self.bin,
            &[],
            &self.path("home"),
            &TermOptions {
                rows,
                cols,
                answer_queries: true,
            },
        )
    }

    /// `issei launch <args> --events <file>` in the background, stdout
    /// and stderr kept.
    pub fn launch(&self, args: &[&str]) -> Launch {
        self.launch_gated(args, None)
    }

    /// Like [`Home::launch`], but nothing reads issei's stdout until
    /// [`Launch::resume`]: a reader that stopped (its pipe fills, issei's
    /// writes wait).
    pub fn launch_stalled(&self, args: &[&str]) -> Launch {
        self.launch_gated(args, Some(Default::default()))
    }

    fn launch_gated(&self, args: &[&str], gate: Option<Gate>) -> Launch {
        let events = self.path(&format!("events-{}.jsonl", next_id()));
        let mut all: Vec<&str> = vec!["launch"];
        all.extend_from_slice(args);
        let ev = events.display().to_string();
        all.extend_from_slice(&["--events", &ev]);
        let mut child = self
            .s
            .std_command(&self.bin, &all, &self.path("home"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn issei launch");
        let out = drain_after(child.stdout.take().unwrap(), gate.clone());
        let err = drain(child.stderr.take().unwrap());
        Launch {
            child,
            events,
            out,
            err,
            gate,
        }
    }

    /// Stop everything and fail on a leftover (see `Scratch::finish`).
    #[track_caller]
    pub fn finish(self) {
        self.s.finish();
    }
}

fn next_id() -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    N.fetch_add(1, Ordering::SeqCst)
}

type Drained = std::sync::Arc<std::sync::Mutex<Vec<u8>>>;

/// Opened (`true`) to let a stalled reader read.
type Gate = std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>;

fn drain(r: impl Read + Send + 'static) -> Drained {
    drain_after(r, None)
}

fn drain_after(mut r: impl Read + Send + 'static, gate: Option<Gate>) -> Drained {
    let buf: Drained = Default::default();
    let sink = buf.clone();
    std::thread::spawn(move || {
        if let Some(g) = gate {
            let (open, cv) = &*g;
            let mut o = open.lock().unwrap();
            while !*o {
                o = cv.wait(o).unwrap();
            }
        }
        let mut b = [0u8; 8192];
        loop {
            match r.read(&mut b) {
                Ok(0) | Err(_) => return,
                Ok(n) => sink.lock().unwrap().extend_from_slice(&b[..n]),
            }
        }
    });
    buf
}

/// A headless `issei launch` and its events file.
pub struct Launch {
    pub child: Child,
    pub events: PathBuf,
    out: Drained,
    err: Drained,
    gate: Option<Gate>,
}

impl Launch {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// A stalled reader ([`Home::launch_stalled`]) reads again.
    pub fn resume(&self) {
        if let Some(g) = &self.gate {
            *g.0.lock().unwrap() = true;
            g.1.notify_all();
        }
    }

    /// issei's resident memory, in KiB (`ps -o rss=`).
    pub fn rss_kib(&self) -> u64 {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &self.pid().to_string()])
            .output()
            .expect("ps");
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0)
    }

    /// Every JSON line issei printed on stdout (`--json`).
    pub fn stdout_events(&self) -> Vec<Value> {
        self.stdout()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// The events so far (whole lines only).
    pub fn events(&self) -> Vec<Value> {
        read_events(&self.events)
    }

    /// Wait until an event matches `pred`; it, or a panic naming `what`
    /// with every event so far.
    #[track_caller]
    pub fn wait_event(&self, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
        let mut found = None;
        let ok = poll_until(REACT, || {
            found = self.events().into_iter().find(|e| pred(e));
            found.is_some()
        });
        assert!(
            ok,
            "timed out waiting for {what}; events:\n{}\nstdout:\n{}\nstderr:\n{}",
            self.events()
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
            self.stdout(),
            self.stderr()
        );
        found.unwrap()
    }

    /// Wait for an event of `kind`.
    #[track_caller]
    pub fn wait_type(&self, kind: &str) -> Value {
        self.wait_event(kind, |e| e["type"] == kind)
    }

    /// The pid of each spawned app (its process group: issei `setsid`s
    /// every app), by app id.
    pub fn spawned(&self) -> Vec<(String, u32)> {
        self.events()
            .iter()
            .filter(|e| e["type"] == "spawned")
            .filter_map(|e| Some((e["app"].as_str()?.to_string(), e["pid"].as_u64()? as u32)))
            .collect()
    }

    pub fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned()
    }

    pub fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.err.lock().unwrap()).into_owned()
    }

    /// SIGTERM issei, wait for its exit (15 s): its code.
    #[track_caller]
    pub fn term(&mut self) -> Option<i32> {
        procs::signal(self.pid(), klug_scenario::libc::SIGTERM);
        self.wait()
    }

    /// Wait for issei's exit (15 s): its code (`None`: a signal).
    #[track_caller]
    pub fn wait(&mut self) -> Option<i32> {
        let mut status = None;
        let ok = poll_until(REACT, || {
            status = self.child.try_wait().ok().flatten();
            status.is_some()
        });
        assert!(ok, "issei launch did not exit\nstderr:\n{}", self.stderr());
        status.unwrap().code()
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        // A stalled reader reads to the end and its thread ends.
        self.resume();
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Every whole JSON line of an events file.
pub fn read_events(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// Where the scenarios' ports come from: below every platform's
/// ephemeral range (macOS 49152-65535, Linux 32768-60999), so the
/// kernel never hands one out - not to another scenario's `bind(0)`, not
/// as an outgoing connection's own port - between the pick and the
/// app's bind.
const PORTS: std::ops::Range<u32> = 20_000..32_000;

/// A free TCP port on 127.0.0.1 (issei's pre-flight would refuse a
/// taken one). See [`free_ports`].
pub fn free_port() -> u16 {
    free_ports(1)
}

/// The first of `n` consecutive free ports on 127.0.0.1, none of them
/// ever given to another scenario of this run: a debug port base, from
/// which issei takes the next free port for each debugged app.
///
/// The kernel's own pick (`bind(0)`) is not enough when scenarios run
/// at once: it gives ports out in order, so the next scenario's pick is
/// the port after this one's - the one issei takes for a second
/// debugged app - and the scenario that started second found its app's
/// port taken (`Address already in use`). Ports here come from
/// [`PORTS`] by a counter of this process, each block once, from an
/// offset of this process's own (another test run on the machine picks
/// elsewhere), and a port something else holds is skipped.
pub fn free_ports(n: u32) -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let span = PORTS.end - PORTS.start - n;
    let offset = std::process::id().wrapping_mul(2_654_435_761) % span;
    for _ in 0..span {
        let i = NEXT.fetch_add(n, Ordering::Relaxed);
        let base = PORTS.start + (offset + i) % span;
        if (base..base + n).all(|p| std::net::TcpListener::bind(("127.0.0.1", p as u16)).is_ok()) {
            return base as u16;
        }
    }
    panic!("no {n} free ports in {PORTS:?}");
}

pub fn port_open(port: u16) -> bool {
    let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    std::net::TcpStream::connect_timeout(&addr, ms(200)).is_ok()
}

/// How an app of the fixture behaves once started.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Behaves {
    /// Prints a line, then serves its port until stopped.
    Serves,
    /// Prints a line with the DB password in it, then exits 3.
    Fails,
    /// Prints a line, then keeps running without opening its port.
    Lingers,
    /// Prints one line of over a MiB whose 64 KiB mark falls inside the
    /// DB password, a short line, then exits 3.
    LongLine,
    /// Prints [`FLOOD`] lines as fast as it can, touches `flooded` in
    /// the scratch folder, then serves its port like `Serves`.
    Floods,
}

/// How many lines a [`Behaves::Floods`] app prints.
pub const FLOOD: usize = 500_000;
/// Each of them.
pub const FLOOD_LINE: &str = "worker: a line of a flood of output, one of very many";

/// The work-shaped fixture: `home/work/acme`, a project with two Python
/// apps in their own folders (`api`, `worker`), each with a uv-style
/// `.venv` (`pyvenv.cfg`, `bin/python` - a stand-in that prints a line
/// and serves its port with `issei fake listen`), a root `.env` holding
/// two secrets and a plain key, and a gitops folder
/// (`home/work/ops/acme`: base values and the envs dit / xq1 / prod).
/// Onboarded through the CLI as a user does.
pub struct Acme {
    pub root: PathBuf,
    pub ops: PathBuf,
    pub api_port: u16,
    pub worker_port: u16,
}

impl Acme {
    pub fn new(h: &Home) -> Acme {
        Acme::with(h, Behaves::Serves, Behaves::Serves)
    }

    /// The files, not onboarded.
    pub fn files_only(h: &Home, api: Behaves, worker: Behaves) -> Acme {
        let root = h.path("home/work/acme");
        let ops = h.path("home/work/ops/acme");
        let (api_port, worker_port) = (free_port(), free_port());
        for (app, port, how) in [("api", api_port, api), ("worker", worker_port, worker)] {
            let dir = root.join(app);
            h.s.write(
                &format!("home/work/acme/{app}/.venv/pyvenv.cfg"),
                "home = /usr/bin\nversion = 3.12.0\n",
            );
            h.s.write(
                &format!("home/work/acme/{app}/pyproject.toml"),
                &format!(
                    "[project]\nname = \"{app}\"\nversion = \"0.1.0\"\n\n[tool.issei]\n\
                     run = [\"uv\", \"run\", \"python\", \"serve.py\", \"--port\", \"{port}\"]\n\
                     port_key = \"PORT\"\nrole = \"service\"\n"
                ),
            );
            h.s.write(
                &format!("home/work/acme/{app}/serve.py"),
                "print('never run: bin/python is a stand-in')\n",
            );
            let body = match how {
                // Run: serve $PORT. Debug (`-m debugpy --listen H:N ...`):
                // also listen on N in this process group, which is what
                // issei takes for debugpy listening.
                Behaves::Serves => format!(
                    "dbg=\"\"\n\
                     while [ $# -gt 0 ]; do case \"$1\" in --listen) dbg=\"${{2##*:}}\"; shift 2 ;; *) shift ;; esac; done\n\
                     echo \"{app} serving on $PORT (log level ${{LOG_LEVEL:-none}})\"\n\
                     if [ -n \"$dbg\" ]; then \"{issei}\" fake listen \"$PORT\" --debug-port \"$dbg\"; \
                     else \"{issei}\" fake listen \"$PORT\"; fi\n",
                    issei = h.bin.display()
                ),
                Behaves::Fails => format!(
                    "echo \"{app}: connecting to $DB_HOST as app:$DB_PASSWORD\"\n\
                     echo \"{app}: refused, giving up\"\nexit 3\n"
                ),
                Behaves::Lingers => format!(
                    "echo \"{app} working\"\n\"{issei}\" fake hang\n",
                    issei = h.bin.display()
                ),
                // 65536 bytes kept: 65529 x's and the password's first 7.
                Behaves::LongLine => format!(
                    "head -c 65529 /dev/zero | tr '\\0' x\n\
                     printf '%s' \"$DB_PASSWORD\"\n\
                     head -c 1048576 /dev/zero | tr '\\0' y\n\
                     echo\n\
                     echo \"{app}: that was long, giving up\"\nexit 3\n"
                ),
                Behaves::Floods => format!(
                    "yes '{FLOOD_LINE}' | head -n {FLOOD}\n\
                     touch \"{flooded}\"\n\
                     echo \"{app} serving on $PORT\"\n\
                     \"{issei}\" fake listen \"$PORT\"\n",
                    flooded = h.path("flooded").display(),
                    issei = h.bin.display()
                ),
            };
            // The shell stays the app's process (no exec): its command
            // line names the scratch folder, so a leftover is caught.
            h.s.write_exe(
                &format!("home/work/acme/{app}/.venv/bin/python"),
                &format!("#!/bin/sh\n# stand-in python for issei scenarios: {app}\n{body}"),
            );
            assert!(dir.join(".venv/bin/python").exists());
        }
        h.s.write("home/work/acme/.env", DOTENV);
        h.s.write(
            "home/work/ops/acme/values.yaml",
            "# invented\napp:\n  environmentVars:\n    SERVICE_NAME: acme\n    DB_HOST: db.base.example.test\n",
        );
        for env in ["dit", "xq1", "prod"] {
            h.s.write(
                &format!("home/work/ops/acme/envs/{env}/values.yaml"),
                &format!(
                    "app:\n  environmentVars:\n    DB_HOST: db.{env}.example.test\n    FEATURE_FLAGS: \"{env}-flags\"\n"
                ),
            );
        }
        Acme {
            root,
            ops,
            api_port,
            worker_port,
        }
    }

    pub fn with(h: &Home, api: Behaves, worker: Behaves) -> Acme {
        let acme = Acme::files_only(h, api, worker);
        acme.onboard(h);
        acme
    }

    /// The fixture with a Rust extension (7.4.0): a pyo3 crate folder
    /// inside the project (`nativedemo/`: a `Cargo.toml` naming pyo3, a
    /// `pyproject.toml` building with maturin), installed editable into
    /// api's venv as `maturin develop` leaves it (a dist-info with
    /// `direct_url.json` pointing at the crate and a `RECORD` naming the
    /// built module, a module of a few bytes); worker stays plain.
    /// Onboarded.
    pub fn with_native(h: &Home) -> Acme {
        let acme = Acme::files_only(h, Behaves::Serves, Behaves::Serves);
        let krate = acme.root.join("nativedemo");
        h.s.write(
            "home/work/acme/nativedemo/Cargo.toml",
            "[package]\nname = \"nativedemo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [lib]\nname = \"nativedemo\"\ncrate-type = [\"cdylib\"]\n\n\
             [dependencies]\npyo3 = { version = \"0.22\", features = [\"extension-module\"] }\n",
        );
        h.s.write(
            "home/work/acme/nativedemo/pyproject.toml",
            "[build-system]\nrequires = [\"maturin>=1.5,<2.0\"]\nbuild-backend = \"maturin\"\n\n\
             [project]\nname = \"nativedemo\"\nrequires-python = \">=3.12\"\n",
        );
        h.s.write(
            "home/work/acme/nativedemo/src/lib.rs",
            "// the pyo3 module (never built here)\n",
        );
        let sp = "home/work/acme/api/.venv/lib/python3.12/site-packages";
        h.s.write(
            &format!("{sp}/nativedemo-0.1.0.dist-info/direct_url.json"),
            &format!(
                "{{\"url\": \"file://{}\", \"dir_info\": {{\"editable\": true}}}}",
                krate.display()
            ),
        );
        h.s.write(
            &format!("{sp}/nativedemo-0.1.0.dist-info/RECORD"),
            "nativedemo/__init__.py,sha256=abc,10\n\
             nativedemo/nativedemo.cpython-312-darwin.so,sha256=def,8\n\
             nativedemo-0.1.0.dist-info/RECORD,,\n",
        );
        h.s.write(&format!("{sp}/nativedemo/__init__.py"), "");
        h.s.write(
            &format!("{sp}/nativedemo/nativedemo.cpython-312-darwin.so"),
            "not elf",
        );
        h.s.write(
            "home/work/acme/worker/.venv/lib/python3.12/site-packages/idna-3.7.dist-info/RECORD",
            "idna/__init__.py,sha256=x,1\n",
        );
        acme.onboard(h);
        acme
    }

    /// `issei onboard` it, as the user does: its gitops folder, its
    /// `.env` for the secrets, no GitHub.
    #[track_caller]
    pub fn onboard(&self, h: &Home) {
        let root_s = self.root.display().to_string();
        let ops_s = self.ops.display().to_string();
        h.ok(&[
            "onboard",
            &root_s,
            "--no-github",
            "--gitops",
            &ops_s,
            "--env-file",
            ".env",
            "--json",
        ]);
    }

    /// Every file and folder of the project, relative to its root.
    pub fn files(&self) -> Vec<String> {
        klug_scenario::scratch::tree(&self.root)
    }

    /// The project's `.env` now.
    pub fn dotenv(&self) -> String {
        std::fs::read_to_string(self.root.join(".env")).unwrap_or_default()
    }
}

/// Assert that the run left nothing: every spawned app's process group
/// is gone (issei `setsid`s each app, so its pid is its group).
#[track_caller]
pub fn groups_gone(spawned: &[(String, u32)]) {
    for (app, pgid) in spawned {
        assert!(
            procs::group_gone_within(*pgid, REACT),
            "{app}'s process group {pgid} still runs: {:?}",
            procs::table()
                .into_iter()
                .filter(|(p, _, _)| procs::pgid_of(*p) == Some(*pgid))
                .collect::<Vec<_>>()
        );
    }
}

/// The first frame of the TUI: its tab bar.
#[track_caller]
pub fn wait_ready(t: &Term) {
    t.wait_text("1 projects", START);
}
