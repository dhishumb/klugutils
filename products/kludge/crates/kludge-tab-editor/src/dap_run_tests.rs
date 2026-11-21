//! Picker `r`: run a launch entry without the debugger (`dap_run.rs`).
//! Real processes (a shell script, `sleep`); every wait polls the tab
//! until the state it is after shows - 60 s is a hang catcher only.
use super::*;
use std::time::{Duration, Instant};

struct Fx {
    tab: EditorTab,
    dir: PathBuf,
    _rt: tokio::runtime::Runtime,
}

impl Drop for Fx {
    fn drop(&mut self) {
        // A run still going is killed with the tab's stop.
        self.tab.dap_terminate();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// An editor whose `debug` document has `hello` (an lldb-dap entry whose
/// program is a script printing `hello`), `nap` (`sleep 30`) and an
/// attach entry; trace in memory only.
fn fixture(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("kludge-ed-run-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("hello.sh");
    fs::write(
        &script,
        "#!/bin/sh\necho hello\necho to-stderr >&2\nexit 0\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let doc = format!(
        "trace = false\n\n\
         [[launch]]\nname = \"hello\"\nadapter = \"lldb-dap\"\nprogram = {script:?}\ncwd = {dir:?}\n\n\
         [[launch]]\nname = \"nap\"\nadapter = \"lldb-dap\"\nprogram = \"sleep\"\nargs = [\"30\"]\n\n\
         [[launch]]\nname = \"py: attach\"\nadapter = \"debugpy\"\nrequest = \"attach\"\n\n\
         [launch.extra]\nconnect = {{ host = \"127.0.0.1\", port = 5678 }}\n",
        script = script.display().to_string(),
        dir = dir.display().to_string(),
    );
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dap = DapManager::new(
        rt.handle().clone(),
        kludge_dap::DebugConfig::parse(&doc).unwrap(),
    );
    let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    let mut tab = EditorTab::new(
        Arc::new(LspManager::new(rt.handle().clone())),
        Arc::new(Config::default()),
        kv,
        Some(Arc::new(dap)),
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    // A buffer, so the leader chords are the editor's.
    tab.open_scratch_text("app", "x = 1\n", "py");
    tab.poll();
    Fx { tab, dir, _rt: rt }
}

fn press(tab: &mut EditorTab, code: KeyCode) {
    tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn feed(tab: &mut EditorTab, keys: &str) {
    for c in keys.chars() {
        press(tab, KeyCode::Char(c));
    }
}

fn status(tab: &EditorTab) -> String {
    tab.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
}

impl Fx {
    /// `F5`, the named entry, `r`.
    fn run(&mut self, name: &str) {
        press(&mut self.tab, KeyCode::F(5));
        let picker = self.tab.dap_picker.as_mut().expect("the launch picker");
        picker.cursor = picker
            .configs
            .iter()
            .position(|c| c.name == name)
            .expect("the launch entry");
        press(&mut self.tab, KeyCode::Char('r'));
        assert!(self.tab.dap_picker.is_none());
    }

    /// The console's text (what the Output pane shows).
    fn console(&self) -> String {
        self.tab.dap_console.doc.text.clone()
    }

    /// Poll until `done`; 60 s catches a hang, it is not the assertion.
    fn wait(&mut self, what: &str, done: impl Fn(&Fx) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            self.tab.poll();
            if done(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "never saw {what}; status {:?}\n{}",
                status(&self.tab),
                self.console()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_ended(&mut self) {
        self.wait("the run's end", |f| f.tab.dap_run.is_none());
    }

    fn wait_started(&mut self) {
        self.wait("the command line", |f| f.console().contains("run: $"));
    }
}

#[cfg(unix)]
#[test]
fn r_runs_the_entry_and_its_output_reaches_the_console() {
    let mut fx = fixture("hello");
    fx.run("hello");
    assert!(
        status(&fx.tab).starts_with("run: hello"),
        "{}",
        status(&fx.tab)
    );
    assert!(fx.tab.dap_panel_open);
    assert!(fx.tab.dap_session.is_none());
    assert_eq!(
        fx.tab.dap_panel_title(false).split(" | ").nth(1),
        Some("run: hello")
    );
    fx.wait_ended();
    fx.wait("the trailer", |f| f.console().contains("exited 0"));
    let console = fx.console();
    // The program's own line (the command line names the script too).
    assert!(console.lines().any(|l| l.trim() == "hello"), "{console}");
    assert!(console.contains("to-stderr"), "{console}");
    assert!(console.contains("--- run hello ---"), "{console}");
    // Each line once.
    assert_eq!(console.matches("to-stderr").count(), 1, "{console}");
    assert_eq!(status(&fx.tab), "run: hello exited 0");
    assert!(
        fx.tab
            .dap_panel_title(false)
            .contains("run: hello exited 0")
    );
    assert!(fx.tab.dap_run.is_none());
    assert!(matches!(fx.tab.dap_state, DapState::Idle));
}

#[test]
fn r_on_an_attach_row_runs_nothing() {
    let mut fx = fixture("attach");
    fx.run("py: attach");
    let st = status(&fx.tab);
    assert!(
        st.contains("run: py: attach: an attach has nothing to run"),
        "{st}"
    );
    assert!(fx.tab.dap_run.is_none());
    assert!(fx.tab.dap_last_run.is_none());
}

#[test]
fn a_second_run_and_f5_are_refused_and_s_f5_kills_it() {
    let mut fx = fixture("nap");
    fx.run("nap");
    assert!(fx.tab.dap_run.is_some());
    fx.wait_started();
    // Another run: refused (the picker cannot open: F5 says so).
    press(&mut fx.tab, KeyCode::F(5));
    assert!(fx.tab.dap_picker.is_none());
    assert!(
        status(&fx.tab).contains("run: nap is still running"),
        "{}",
        status(&fx.tab)
    );
    // The run path itself refuses too.
    let cfg = fx.tab.dap_last_run.clone().unwrap();
    fx.tab.dap_run_resolved(cfg);
    assert!(
        status(&fx.tab).contains("is still running"),
        "{}",
        status(&fx.tab)
    );
    // S-F5 stops it.
    fx.tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::F(5),
        KeyModifiers::SHIFT,
    )));
    assert_eq!(status(&fx.tab), "run: stopping nap");
    fx.wait_ended();
    assert!(status(&fx.tab).contains("killed"), "{}", status(&fx.tab));
    fx.wait("the trailer", |f| f.console().contains("run: killed in"));
}

#[cfg(unix)]
#[test]
fn leader_d_r_runs_the_last_run_again() {
    let mut fx = fixture("again");
    fx.run("hello");
    fx.wait_ended();
    fx.wait("the trailer", |f| f.console().contains("exited 0"));
    assert_eq!(fx.console().matches("run: $").count(), 1);
    feed(&mut fx.tab, " dr");
    assert!(
        fx.tab.dap_session.is_none(),
        "a run again, not a debug launch"
    );
    fx.wait("a second command line", |f| {
        f.console().matches("run: $").count() == 2
    });
    fx.wait_ended();
    fx.wait("a second trailer", |f| {
        f.console().matches("exited 0").count() == 2
    });
}

#[test]
fn leader_d_r_kills_a_running_run_and_starts_it_again() {
    let mut fx = fixture("restart");
    fx.run("nap");
    fx.wait_started();
    feed(&mut fx.tab, " dr");
    assert!(
        status(&fx.tab).contains("restarting nap"),
        "{}",
        status(&fx.tab)
    );
    fx.wait("the rerun", |f| {
        f.console().matches("run: $").count() == 2 && f.tab.dap_run.is_some()
    });
    assert!(fx.console().contains("run: killed in"));
}

#[test]
fn the_picker_says_r_runs() {
    let mut fx = fixture("help");
    press(&mut fx.tab, KeyCode::F(5));
    let table = fx.tab.here();
    assert_eq!(table.here, "Here: debug picker");
    assert!(
        table
            .keys
            .iter()
            .any(|(k, short, _)| *k == "r" && *short == "run")
    );
    let help = fx.tab.help_sections();
    assert!(
        help.iter()
            .filter(|s| s.title == "Editor - debug launch picker (F5)")
            .flat_map(|s| s.bindings.iter())
            .any(|(k, _)| *k == "r")
    );
}
