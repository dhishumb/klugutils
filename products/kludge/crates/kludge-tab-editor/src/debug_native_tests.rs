//! 8.21: a Python app's rust debugger beside debugpy (`debug_native.rs`).
//! Both debuggers are in-process fakes (`DapFake`): debugpy's names its
//! pid in a `process` event, the "lldb-dap" is reached through `[native]
//! adapter = "connect://..."`. The machine the permission checks read is
//! [`TestHost`] (never this Mac's); an install runs a stand-in `brew`
//! script in the test's own folder. The tests wait on what the editor
//! shows or the fakes received (60 s catches a hang).
use super::*;
use kludge_dap::native::{NativeHost, Os};
use std::sync::atomic::AtomicUsize;

/// A machine made of answers; files exist only under `scratch`.
struct TestHost {
    devtools_on: bool,
    brew: Option<PathBuf>,
    /// `lldb-dap` "on PATH" once this file exists (an install made it).
    adapter: Option<PathBuf>,
    scratch: PathBuf,
    /// How often developer mode was asked (once per check).
    devtools_asked: AtomicUsize,
}

impl TestHost {
    fn new(scratch: &Path) -> Self {
        Self {
            devtools_on: true,
            brew: None,
            adapter: None,
            scratch: scratch.to_path_buf(),
            devtools_asked: AtomicUsize::new(0),
        }
    }
}

impl NativeHost for TestHost {
    fn os(&self) -> Os {
        Os::Mac
    }
    fn which(&self, name: &str) -> Option<PathBuf> {
        match name {
            "brew" => self.brew.clone(),
            "lldb-dap" => self.adapter.clone().filter(|p| p.is_file()),
            _ => None,
        }
    }
    fn path_dirs(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn is_file(&self, p: &Path) -> bool {
        p.starts_with(&self.scratch) && p.is_file()
    }
    fn developer_dir(&self) -> Option<PathBuf> {
        None
    }
    fn xcrun(&self, _name: &str) -> Option<PathBuf> {
        None
    }
    fn devtools_status(&self) -> Option<String> {
        self.devtools_asked.fetch_add(1, Ordering::SeqCst);
        Some(if self.devtools_on {
            "Developer mode is currently enabled.".into()
        } else {
            "Developer mode is currently disabled.".into()
        })
    }
    fn groups(&self) -> Vec<String> {
        vec!["staff".into(), "admin".into()]
    }
    fn ptrace_scope(&self) -> Option<u8> {
        None
    }
    fn has_cap_sys_ptrace(&self) -> bool {
        false
    }
    fn exe_of(&self, _pid: u32) -> Option<PathBuf> {
        None
    }
    fn home(&self) -> Option<PathBuf> {
        None
    }
    fn user(&self) -> String {
        "dev".into()
    }
}

/// The debug document with `[native]` lines; set before the set opens
/// (each app's manager is a sibling, which copies it).
fn native_config(tab: &EditorTab, lines: &str) {
    let text = format!("trace = false\n[native]\n{lines}\n");
    tab.dap
        .as_ref()
        .unwrap()
        .set_config(kludge_dap::DebugConfig::parse(&text).unwrap());
}

/// The `api` app (its root `<dir>/api`) as Issei marks a native one: its
/// crate at `<dir>/api/crate`, no pid (debugpy's `process` event says it).
fn native_app(dir: &Path, port: u16, symbols: &str) -> DebugAppArg {
    let mut a = at(dir, "api", "api", port);
    a.native = Some(debug_set::NativeArg {
        python_pid: None,
        crates: vec![dir.join("api/crate").display().to_string()],
        modules: vec![dir.join("api/.venv/nd.so").display().to_string()],
        symbols: Some(symbols.into()),
    });
    a
}

fn nlink(tab: &EditorTab) -> Option<debug_native::NLink> {
    tab.debug_set.as_ref().unwrap().apps[0]
        .native
        .as_ref()
        .map(|n| n.link.clone())
}

fn side(tab: &EditorTab) -> debug_native::Side {
    tab.debug_set.as_ref().unwrap().side
}

/// The front app's console lines (its Python trace) holding `what`.
fn console_count(tab: &EditorTab, what: &str) -> usize {
    tab.dap_trace()
        .map(|t| {
            t.recent_lines(4000)
                .into_iter()
                .filter(|l| l.contains(what))
                .count()
        })
        .unwrap_or(0)
}

fn press_f5(tab: &mut EditorTab) {
    tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::F(5),
        KeyModifiers::NONE,
    )));
}

/// A native app: debugpy attaches, then lldb-dap to the pid debugpy
/// named. A `.rs` breakpoint goes to lldb-dap only, a `.py` one to
/// debugpy only. A stop in Rust reads `[stopped: rust]` with lldb's
/// stack; F5 continues lldb and Python's side comes back.
#[test]
fn a_native_app_gets_two_debuggers_and_a_rust_stop_says_rust() {
    let mut fx = fixture("native-two");
    let dir = fx.dir.clone();
    let lib = dir.join("api/crate/src/lib.rs");
    fs::create_dir_all(lib.parent().unwrap()).unwrap();
    fs::write(&lib, "fn a() {}\nfn b() {}\nfn c() {}\n").unwrap();
    let app_py = dir.join("api/app.py");
    let (py, rust) = (DapFake::start(), DapFake::start());
    py.lock().process_pid = Some(4242);
    native_config(
        &fx.tab,
        &format!("adapter = \"connect://127.0.0.1:{}\"", rust.port),
    );
    fx.tab
        .set_native_host(Arc::new(TestHost::new(&dir)) as debug_native::HostArc);
    fx.tab.toggle_breakpoint(&lib, 2);
    fx.tab.toggle_breakpoint(&app_py, 3);
    open_set(&mut fx.tab, "nat", vec![native_app(&dir, py.port, "yes")]);
    wait(&mut fx.tab, "rust attached", |t| {
        nlink(t) == Some(debug_native::NLink::Attached)
    });
    wait(&mut fx.tab, "rust configured", |_| {
        rust.count("configurationDone") == 1
    });
    // lldb-dap attached to debugpy's pid; the breakpoints went by file.
    assert_eq!(rust.last_attach().unwrap()["pid"], 4242);
    assert_eq!(rust.last_bps(&lib), Some(vec![2]));
    assert_eq!(rust.last_bps(&app_py), None, "no .py to lldb-dap");
    assert_eq!(py.last_bps(&app_py), Some(vec![3]));
    assert_eq!(
        py.bps_for(&lib),
        Vec::<Vec<u32>>::new(),
        "no .rs to debugpy"
    );
    assert_eq!(header(&fx.tab), "1 api [attached + native]");
    // One toggled now goes the same way.
    fx.tab.toggle_breakpoint(&lib, 3);
    fx.tab.push_breakpoints_for(&lib);
    wait(&mut fx.tab, "line 3 to rust", |_| {
        rust.last_bps(&lib) == Some(vec![2, 3])
    });
    assert!(py.bps_for(&lib).is_empty());

    // Rust stops: the header says so, lldb's stack is the panel's.
    rust.stop(&lib, 2);
    wait(&mut fx.tab, "stopped in rust", |t| {
        header(t) == "1 api [stopped: rust]"
    });
    assert_eq!(side(&fx.tab), debug_native::Side::Native);
    assert!(status(&fx.tab).contains("python is paused while rust is stopped"));
    wait(&mut fx.tab, "the rust frame", |t| {
        active_path_row(t).is_some_and(|(p, row)| p == lib && row == 1)
    });
    // F5 continues lldb (not debugpy); Python's side comes back out.
    let py_continues = py.count("continue");
    press_f5(&mut fx.tab);
    wait(&mut fx.tab, "rust continued", |_| {
        rust.count("continue") == 1
    });
    wait_ticking(&mut fx.tab, "python's side back", |t| {
        side(t) == debug_native::Side::Python
    });
    assert_eq!(py.count("continue"), py_continues);
    assert_eq!(header(&fx.tab), "1 api [attached + native]");
}

/// Developer mode off: no attach at all, one line naming the fix (said
/// once), Python debugging as before.
#[test]
fn developer_mode_off_no_attach_and_python_intact() {
    let mut fx = fixture("native-devmode");
    let dir = fx.dir.clone();
    let (py, rust) = (DapFake::start(), DapFake::start());
    py.lock().process_pid = Some(4242);
    native_config(
        &fx.tab,
        &format!("adapter = \"connect://127.0.0.1:{}\"", rust.port),
    );
    let mut host = TestHost::new(&dir);
    host.devtools_on = false;
    fx.tab
        .set_native_host(Arc::new(host) as debug_native::HostArc);
    open_set(&mut fx.tab, "nat", vec![native_app(&dir, py.port, "yes")]);
    wait(&mut fx.tab, "rust off", |t| {
        matches!(nlink(t), Some(debug_native::NLink::Failed(_)))
    });
    let line = "rust debugging is off: run `sudo DevToolsSecurity -enable` once";
    assert!(status(&fx.tab).contains(line), "{}", status(&fx.tab));
    wait(&mut fx.tab, "python configured", |_| {
        py.count("configurationDone") == 1
    });
    assert_eq!(rust.count("initialize"), 0, "nothing attached");
    assert_eq!(link(&fx.tab, 0), Link::Attached);
    assert_eq!(header(&fx.tab), "1 api [attached + native off]");
    // Polled on, the line is not said again.
    for _ in 0..20 {
        fx.tab.poll();
    }
    assert_eq!(console_count(&fx.tab, "DevToolsSecurity -enable"), 1);
}

/// The native adapter dies: the line says so, the app and its Python
/// debugger stay, nothing retries by itself; `<leader> d m` attaches
/// again.
#[test]
fn the_native_adapter_dying_keeps_the_app_and_python() {
    let mut fx = fixture("native-dies");
    let dir = fx.dir.clone();
    let (py, rust) = (DapFake::start(), DapFake::start());
    py.lock().process_pid = Some(4242);
    native_config(
        &fx.tab,
        &format!("adapter = \"connect://127.0.0.1:{}\"", rust.port),
    );
    fx.tab
        .set_native_host(Arc::new(TestHost::new(&dir)) as debug_native::HostArc);
    open_set(&mut fx.tab, "nat", vec![native_app(&dir, py.port, "yes")]);
    wait(&mut fx.tab, "rust attached", |t| {
        nlink(t) == Some(debug_native::NLink::Attached)
    });
    rust.restart_down();
    wait(&mut fx.tab, "rust ended", |t| {
        matches!(nlink(t), Some(debug_native::NLink::Failed(_)))
    });
    assert!(
        status(&fx.tab).contains("python debugging carries on"),
        "{}",
        status(&fx.tab)
    );
    assert_eq!(link(&fx.tab, 0), Link::Attached);
    assert!(py.connected());
    assert_eq!(py.count("disconnect"), 0);
    // `<leader> d m` attaches it again once it listens.
    rust.restart_up();
    feed(&mut fx.tab, " dm");
    wait(&mut fx.tab, "rust attached again", |t| {
        nlink(t) == Some(debug_native::NLink::Attached)
    });
    assert_eq!(rust.lock().attach_args.len(), 2);
}

/// `<leader> d m` lets the rust debugger go (debugpy stays); closing the
/// set lets lldb go before debugpy.
#[test]
fn leader_d_m_and_close_detach_rust_first() {
    let mut fx = fixture("native-order");
    let dir = fx.dir.clone();
    let (py, rust) = (DapFake::start(), DapFake::start());
    py.lock().process_pid = Some(4242);
    native_config(
        &fx.tab,
        &format!("adapter = \"connect://127.0.0.1:{}\"", rust.port),
    );
    fx.tab
        .set_native_host(Arc::new(TestHost::new(&dir)) as debug_native::HostArc);
    open_set(&mut fx.tab, "nat", vec![native_app(&dir, py.port, "no")]);
    wait(&mut fx.tab, "rust attached", |t| {
        nlink(t) == Some(debug_native::NLink::Attached)
    });
    // symbols: no - said once, with the fix.
    assert_eq!(console_count(&fx.tab, "maturin develop"), 1);
    feed(&mut fx.tab, " dm");
    wait(&mut fx.tab, "rust let go", |_| {
        rust.count("disconnect") == 1
    });
    assert_eq!(nlink(&fx.tab), Some(debug_native::NLink::Off));
    assert_eq!(py.count("disconnect"), 0);
    assert_eq!(header(&fx.tab), "1 api [attached]");
    feed(&mut fx.tab, " dm");
    wait(&mut fx.tab, "rust again", |t| {
        nlink(t) == Some(debug_native::NLink::Attached)
    });
    fx.tab.debug_set_close();
    wait(&mut fx.tab, "both let go", |_| {
        rust.count("disconnect") == 2 && py.count("disconnect") == 1
    });
    let (r, p) = (rust.lock().disconnect_seq, py.lock().disconnect_seq);
    assert!(r.unwrap() < p.unwrap(), "rust {r:?} before python {p:?}");
}

/// Stopping the debug (`S-F5`) or closing the set while lldb holds the
/// process stopped in Rust: lldb's `disconnect` goes first, without
/// `terminateDebuggee` (lldb-dap detaches and the process runs on), then
/// debugpy's; the Python side is back in the editor's slot. Never the
/// app left stopped under a debugger that is gone.
#[test]
fn stopping_while_rust_is_stopped_lets_rust_go_first_and_resumes() {
    let mut fx = fixture("native-stop-stopped");
    let dir = fx.dir.clone();
    let lib = dir.join("api/crate/src/lib.rs");
    fs::create_dir_all(lib.parent().unwrap()).unwrap();
    fs::write(&lib, "fn a() {}\nfn b() {}\n").unwrap();
    let (py, rust) = (DapFake::start(), DapFake::start());
    py.lock().process_pid = Some(4242);
    native_config(
        &fx.tab,
        &format!("adapter = \"connect://127.0.0.1:{}\"", rust.port),
    );
    fx.tab
        .set_native_host(Arc::new(TestHost::new(&dir)) as debug_native::HostArc);
    fx.tab.toggle_breakpoint(&lib, 2);
    open_set(&mut fx.tab, "nat", vec![native_app(&dir, py.port, "yes")]);
    wait(&mut fx.tab, "rust configured", |_| {
        rust.count("configurationDone") == 1
    });
    rust.stop(&lib, 2);
    wait(&mut fx.tab, "stopped in rust", |t| {
        header(t) == "1 api [stopped: rust]"
            && t.buffers.iter().any(|b| {
                b.status
                    .as_ref()
                    .is_some_and(|(s, _)| s.starts_with("stopped at line "))
            })
    });
    // S-F5: the front app's debuggers off.
    fx.tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::F(5),
        KeyModifiers::SHIFT,
    )));
    wait(&mut fx.tab, "both let go", |_| {
        rust.count("disconnect") == 1 && py.count("disconnect") == 1
    });
    let (r, p) = (rust.lock().disconnect_seq, py.lock().disconnect_seq);
    assert!(r.unwrap() < p.unwrap(), "rust {r:?} before python {p:?}");
    assert_eq!(
        rust.lock().disconnect_args.as_ref().unwrap()["terminateDebuggee"],
        false
    );
    assert_eq!(side(&fx.tab), debug_native::Side::Python);
    assert_eq!(nlink(&fx.tab), Some(debug_native::NLink::Off));
    assert_eq!(header(&fx.tab), "1 api [off]");
    // The stop's marks went with it (the real run left `stopped at line
    // 30` on the buffer).
    assert!(
        fx.tab.buffers.iter().all(|b| !b
            .status
            .as_ref()
            .is_some_and(|(s, _)| s.starts_with("stopped at line "))),
        "a stale stop line"
    );

    // On again, stopped in rust again, then the set closes (a pane
    // closed, the session's end): the same order.
    feed(&mut fx.tab, " dd");
    wait(&mut fx.tab, "rust again", |t| {
        nlink(t) == Some(debug_native::NLink::Attached)
    });
    wait(&mut fx.tab, "rust configured again", |_| {
        rust.count("configurationDone") == 2
    });
    rust.stop(&lib, 2);
    wait(&mut fx.tab, "stopped in rust again", |t| {
        header(t) == "1 api [stopped: rust]"
    });
    fx.tab.debug_set_close();
    wait(&mut fx.tab, "both let go again", |_| {
        rust.count("disconnect") == 2 && py.count("disconnect") == 2
    });
    let (r, p) = (rust.lock().disconnect_seq, py.lock().disconnect_seq);
    assert!(r.unwrap() < p.unwrap(), "rust {r:?} before python {p:?}");
    assert_eq!(
        rust.lock().disconnect_args.as_ref().unwrap()["terminateDebuggee"],
        false
    );
}

/// A stand-in `brew` in the test's folder: logs each run to `runs`, then
/// `body`.
fn stand_in_brew(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("brew-bin");
    fs::create_dir_all(&bin).unwrap();
    let p = bin.join("brew");
    fs::write(
        &p,
        format!(
            "#!/bin/sh\necho \"$*\" >> {}\n{body}\n",
            dir.join("runs").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn runs(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("runs"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// No lldb-dap, brew there: `brew install lldb` runs once, its lines in
/// the console; it fails - said with the command, remembered, and a later
/// debug does not try again by itself.
#[test]
fn a_failed_install_is_said_remembered_and_not_retried() {
    let mut fx = fixture("native-install-fail");
    let dir = fx.dir.clone();
    let py = DapFake::start();
    py.lock().process_pid = Some(4242);
    native_config(&fx.tab, "install = \"auto\"");
    let mut host = TestHost::new(&dir);
    host.brew = Some(stand_in_brew(&dir, "echo 'Error: no bottle'; exit 1"));
    let host = Arc::new(host);
    fx.tab
        .set_native_host(host.clone() as debug_native::HostArc);
    open_set(&mut fx.tab, "nat", vec![native_app(&dir, py.port, "yes")]);
    wait(&mut fx.tab, "the install failed", |t| {
        matches!(nlink(t), Some(debug_native::NLink::Failed(_)))
    });
    assert_eq!(runs(&dir), vec!["install lldb".to_string()]);
    assert_eq!(console_count(&fx.tab, "install: Error: no bottle"), 1);
    assert!(
        status(&fx.tab).contains("run `brew install lldb` by hand"),
        "{}",
        status(&fx.tab)
    );
    // Remembered: a new set (a later debug) says it and runs nothing.
    fx.tab.debug_set_close();
    let py2 = DapFake::start();
    py2.lock().process_pid = Some(4243);
    open_set(&mut fx.tab, "nat2", vec![native_app(&dir, py2.port, "yes")]);
    wait(&mut fx.tab, "the remembered failure", |t| {
        matches!(nlink(t), Some(debug_native::NLink::Failed(_)))
    });
    assert_eq!(runs(&dir).len(), 1, "not retried by itself");
    assert!(
        status(&fx.tab).contains("install failed"),
        "{}",
        status(&fx.tab)
    );
}

/// `<leader> d m` while the install runs cancels it (its group too).
#[test]
fn leader_d_m_cancels_an_install() {
    let mut fx = fixture("native-install-cancel");
    let dir = fx.dir.clone();
    let py = DapFake::start();
    py.lock().process_pid = Some(4242);
    native_config(&fx.tab, "install = \"auto\"");
    let mut host = TestHost::new(&dir);
    host.brew = Some(stand_in_brew(&dir, "echo started; sleep 30"));
    fx.tab
        .set_native_host(Arc::new(host) as debug_native::HostArc);
    open_set(&mut fx.tab, "nat", vec![native_app(&dir, py.port, "yes")]);
    wait(&mut fx.tab, "installing", |t| {
        console_count(t, "install: started") == 1
    });
    assert_eq!(nlink(&fx.tab), Some(debug_native::NLink::Installing));
    feed(&mut fx.tab, " dm");
    wait(&mut fx.tab, "cancelled", |t| {
        matches!(nlink(t), Some(debug_native::NLink::Failed(_)))
    });
    assert!(
        status(&fx.tab).contains("install cancelled"),
        "{}",
        status(&fx.tab)
    );
    assert_eq!(link(&fx.tab, 0), Link::Attached, "python carries on");
}

/// The install succeeds: the permission is checked again before the
/// attach (an install never skips it), then lldb-dap is started.
#[test]
fn after_an_install_the_permission_is_checked_before_the_attach() {
    let mut fx = fixture("native-install-ok");
    let dir = fx.dir.clone();
    let py = DapFake::start();
    py.lock().process_pid = Some(4242);
    native_config(&fx.tab, "install = \"auto\"");
    let adapter = dir.join("brew-bin/lldb-dap");
    let mut host = TestHost::new(&dir);
    // The stand-in "installs" an lldb-dap that exits at once.
    host.brew = Some(stand_in_brew(
        &dir,
        &format!(
            "printf '#!/bin/sh\\nexit 3\\n' > {a}; chmod 755 {a}; echo poured",
            a = adapter.display()
        ),
    ));
    host.adapter = Some(adapter.clone());
    let host = Arc::new(host);
    fx.tab
        .set_native_host(host.clone() as debug_native::HostArc);
    open_set(&mut fx.tab, "nat", vec![native_app(&dir, py.port, "yes")]);
    wait(&mut fx.tab, "installed then attach tried", |t| {
        console_count(t, "lldb-dap installed") == 1
            && matches!(
                nlink(t),
                Some(debug_native::NLink::Attaching | debug_native::NLink::Failed(_))
            )
    });
    assert!(adapter.is_file());
    assert_eq!(
        host.devtools_asked.load(Ordering::SeqCst),
        2,
        "the permission before the install's check and again after it"
    );
    assert_eq!(
        console_count(&fx.tab, &format!("attaching {}", adapter.display())),
        1
    );
}

/// No brew: one line naming what to run by hand; nothing spawned.
#[test]
fn no_brew_says_what_to_run_and_spawns_nothing() {
    let mut fx = fixture("native-nobrew");
    let dir = fx.dir.clone();
    let py = DapFake::start();
    py.lock().process_pid = Some(4242);
    native_config(&fx.tab, "install = \"auto\"");
    fx.tab
        .set_native_host(Arc::new(TestHost::new(&dir)) as debug_native::HostArc);
    open_set(&mut fx.tab, "nat", vec![native_app(&dir, py.port, "yes")]);
    wait(&mut fx.tab, "the line", |t| {
        matches!(nlink(t), Some(debug_native::NLink::Failed(_)))
    });
    assert!(
        status(&fx.tab).contains("xcode-select --install"),
        "{}",
        status(&fx.tab)
    );
    assert!(fx.tab.debug_set.as_ref().unwrap().install.is_none());
    assert!(runs(&dir).is_empty());
}

/// An app Issei did not mark native gets no rust debugger by itself.
#[test]
fn a_plain_app_gets_no_rust_debugger() {
    let mut fx = fixture("native-plain");
    let dir = fx.dir.clone();
    let (py, rust) = (DapFake::start(), DapFake::start());
    py.lock().process_pid = Some(4242);
    native_config(
        &fx.tab,
        &format!("adapter = \"connect://127.0.0.1:{}\"", rust.port),
    );
    fx.tab
        .set_native_host(Arc::new(TestHost::new(&dir)) as debug_native::HostArc);
    open_set(&mut fx.tab, "plain", vec![at(&dir, "api", "api", py.port)]);
    wait(&mut fx.tab, "python configured", |_| {
        py.count("configurationDone") == 1
    });
    for _ in 0..20 {
        fx.tab.poll();
    }
    assert_eq!(nlink(&fx.tab), None);
    assert_eq!(rust.count("initialize"), 0);
    assert_eq!(header(&fx.tab), "1 api [attached]");
}
