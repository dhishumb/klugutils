//! Python + Rust debugging (3.56.0): a Python app whose Issei `native`
//! is non-null (Issei 7.4.0: it loads a pyo3 / maturin extension) is
//! debugged on both sides on the Kludge route - debugpy for the Python,
//! lldb-dap on the same process for the Rust (Kludge 8.21.0 attaches it
//! itself through `kludge debug --project`). Pluck says so on the row
//! (`ROUTE`) and says what is missing for the Rust side, from `kludge
//! debug --native-check --json`, asked once per run on a thread (it only
//! reads: no install, no attach, no dialog). With an older Kludge or
//! Issei the row stays as it was and Shift+Enter's footer names the
//! version (`versions`).

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::Deserialize;

use super::debug::{dotted, have};
use super::{Item, Waker};
use crate::sources::cli::{self, Runner};

/// The oldest Kludge whose `debug --project` attaches the Rust side and
/// that has `debug --native-check`.
pub const KLUDGE_NATIVE: (u32, u32, u32) = (8, 21, 0);
/// The oldest Issei whose `list --json` and `debug_ready` carry `native`.
pub const ISSEI_NATIVE: (u32, u32, u32) = (7, 4, 0);
/// How long `kludge debug --native-check` may take (it reads a few
/// system settings, never the network).
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
/// What the row and the chooser say of a native app's debug.
pub const ROUTE: &str = "python + rust";
/// The install Kludge runs on the first debug when it says nothing else.
const BREW_LLDB: &str = "brew install lldb";

/// `kludge debug --native-check --json` (Kludge 8.21.0), the fields
/// Pluck reads; anything else in it is ignored.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Check {
    #[serde(default)]
    pub ready: bool,
    /// `ready` / `off` / `blocked` / `will-install` / `ask-install` /
    /// `not-installed` / `install-failed` / `bad-config`.
    #[serde(default)]
    pub state: String,
    /// Kludge's own sentence for it.
    #[serde(default)]
    pub line: String,
    /// The install it would run (`brew install lldb`), when there is one.
    #[serde(default)]
    pub install: Option<String>,
}

/// The check as asked: None not yet, Some(None) no answer (no Kludge, a
/// failure, a timeout, output that is not its JSON).
pub type Answer = Option<Option<Check>>;

/// The route's versions: Kludge `KLUDGE_NATIVE` and Issei `ISSEI_NATIVE`
/// or later. Err: which one is too old, for the footer (the shape of
/// `debug::one_tab_versions`' reasons).
pub fn versions(
    kludge: Option<(u32, u32, u32)>,
    issei: Option<(u32, u32, u32)>,
) -> Result<(), String> {
    if !kludge.is_some_and(|v| v >= KLUDGE_NATIVE) {
        return Err(format!(
            "Kludge {} debugs the Rust side too ({})",
            dotted(KLUDGE_NATIVE),
            have(kludge)
        ));
    }
    if !issei.is_some_and(|v| v >= ISSEI_NATIVE) {
        return Err(format!(
            "the Rust side needs Issei {} ({})",
            dotted(ISSEI_NATIVE),
            have(issei)
        ));
    }
    Ok(())
}

/// The check's JSON (stdout, whatever the exit code); None for anything
/// else.
pub fn parse(text: &str) -> Option<Check> {
    let v: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    if !v.is_object() || v.get("state").is_none() {
        return None;
    }
    serde_json::from_value(v).ok()
}

/// The prerequisite line under the row: None when the Rust side is
/// ready. `will-install` is "available, will install": the debug works,
/// and the first one installs lldb-dap; the line says so in those words
/// whatever Kludge's sentence was.
pub fn line(c: &Check) -> Option<String> {
    if c.ready || c.state == "ready" {
        return None;
    }
    if c.state == "will-install" {
        let install = c
            .install
            .as_deref()
            .map(str::trim)
            .filter(|i| !i.is_empty())
            .unwrap_or(BREW_LLDB);
        let want = format!("will be installed on first debug ({install})");
        return Some(if c.line.contains(&want) {
            c.line.trim().to_string()
        } else {
            format!("rust debugging: lldb-dap {want}")
        });
    }
    let l = c.line.lines().next().unwrap_or("").trim();
    Some(if l.is_empty() {
        format!("rust debugging: {}", c.state.trim())
    } else {
        l.to_string()
    })
}

/// `kludge debug --native-check --json` through `runner`: its answer on
/// exit 0 (ready) or 1 (not ready, the JSON still on stdout); None for
/// anything else (exit 2: a Kludge without the flag; no start; a
/// timeout). Run on a thread, never the UI's.
pub fn ask(runner: &dyn Runner, timeout: Duration) -> Option<Check> {
    let args: Vec<String> = ["debug", "--native-check", "--json"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (code, out) = cli::answer(&crate::sources::kludge::TOOL, runner, &args, timeout, None);
    match (code, out) {
        (Some(0 | 1), Ok(o)) => parse(&o.text),
        _ => None,
    }
}

/// How often a not-ready answer may be asked again when the source opens.
pub const REASK_EVERY: Duration = Duration::from_secs(30);

/// CodeLLDB's extension id: what Issei's `issei: <app> native` entry
/// (`"type": "lldb"`) needs in VS Code and its kin.
pub const CODELLDB: &str = "vadimcn.vscode-lldb";

/// Issei's `editor-command` (Err: it could not be read) and whether
/// CodeLLDB is installed for that editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorAnswer {
    pub command: Result<String, String>,
    pub codelldb: bool,
}

/// The way a Debug from Pluck goes for the Rust side, by config
/// `debug_editor` and Issei's editor (`editor::decide`'s rule).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// Kludge attaches lldb-dap itself.
    Kludge,
    /// The editor route with a VS Code-family editor (its name): Issei's
    /// launch.json has `issei: <app> python + rust (<env>)`, through
    /// CodeLLDB.
    Vscode(String),
    /// Another editor: nothing Pluck can say of its Rust side.
    Other,
    /// Issei's editor not read yet.
    Unknown,
}

/// A VS Code-family editor (CodeLLDB runs in it): where its extensions
/// live under `$HOME`.
fn vscode_family(command: &str) -> Option<&'static [&'static str]> {
    match super::editor::program(command).as_str() {
        "code" => Some(&[".vscode/extensions"]),
        "code-insiders" => Some(&[".vscode-insiders/extensions"]),
        "codium" | "vscodium" => Some(&[".vscode-oss/extensions"]),
        "cursor" => Some(&[".cursor/extensions"]),
        "windsurf" => Some(&[".windsurf/extensions"]),
        _ => None,
    }
}

/// Whether CodeLLDB is installed for `command` under `home`: a folder
/// `vadimcn.vscode-lldb-<version>` in its extensions (one folder read, no
/// editor started).
pub fn codelldb_installed(command: &str, home: Option<&std::path::Path>) -> bool {
    let (Some(dirs), Some(home)) = (vscode_family(command), home) else {
        return false;
    };
    let prefix = format!("{CODELLDB}-");
    dirs.iter().any(|d| {
        std::fs::read_dir(home.join(d)).is_ok_and(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        })
    })
}

/// The way for config `over` and Issei's editor answer.
pub fn way(over: &str, editor: Option<&EditorAnswer>) -> Way {
    if over == "kludge" {
        return Way::Kludge;
    }
    let forced = over == "editor";
    let Some(e) = editor else {
        return Way::Unknown;
    };
    let command = match &e.command {
        Ok(c) => c.trim(),
        Err(_) if forced => "",
        Err(_) => return Way::Kludge,
    };
    if !forced && (command.is_empty() || super::editor::is_kludge(command)) {
        return Way::Kludge;
    }
    if vscode_family(command).is_some() {
        let ed = super::editor::Editor {
            command: command.to_string(),
            args: Vec::new(),
            open: false,
            terminal: false,
        };
        return Way::Vscode(ed.name());
    }
    Way::Other
}

/// The prerequisite line on the VS Code way: None when CodeLLDB is there.
pub fn vscode_line(editor: &str, codelldb: bool) -> Option<String> {
    (!codelldb).then(|| {
        format!(
            "rust debugging in {editor}: install the CodeLLDB extension ({CODELLDB}), then start `issei: <app> python + rust` in Run and Debug"
        )
    })
}

impl super::IsseiSource {
    /// Kludge's native check and Issei's editor, once per run on a thread
    /// each, only once some listed app is native (nothing to say
    /// otherwise): the editor when the route may be the editor's (config
    /// `debug_editor` not `kludge`) and Issei is `ISSEI_NATIVE` or later;
    /// the check once the way is Kludge's with both versions
    /// (`native_route`).
    pub(super) fn ask_native(&self, wake: &Waker) {
        if !self
            .projects
            .iter()
            .any(|p| p.apps.iter().any(super::parse::App::is_native))
        {
            return;
        }
        self.ask_native_editor(wake);
        if self.native_answer().is_some() || self.native_asking.load(Ordering::SeqCst) {
            return;
        }
        let Some((_, r)) = self.kludge.clone() else {
            return;
        };
        if !self.native_route() {
            return;
        }
        if self.native_asking.swap(true, Ordering::SeqCst) {
            return;
        }
        let (answer, asking, wake, timeout) = (
            self.native_check.clone(),
            self.native_asking.clone(),
            wake.clone(),
            self.native_timeout,
        );
        std::thread::spawn(move || {
            let c = ask(&*r, timeout);
            match &c {
                Some(c) => say!(
                    "issei: kludge native check: {} (ready {})",
                    c.state,
                    c.ready
                ),
                None => say!("issei: kludge native check: no answer"),
            }
            *answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
            asking.store(false, Ordering::SeqCst);
            wake();
        });
    }

    /// Issei's `editor-command` (one `settings get`) and CodeLLDB beside
    /// it, on a thread.
    fn ask_native_editor(&self, wake: &Waker) {
        if self.debug_editor == "kludge"
            || self.native_editor_answer().is_some()
            || self.native_editor_asking.load(Ordering::SeqCst)
        {
            return;
        }
        let issei = match &self.version {
            super::Version::Known(Ok(Some(v)), _) => *v,
            _ => return,
        };
        if issei < ISSEI_NATIVE || self.native_editor_asking.swap(true, Ordering::SeqCst) {
            return;
        }
        let (answer, asking, wake, runner, home) = (
            self.native_editor.clone(),
            self.native_editor_asking.clone(),
            wake.clone(),
            self.runner.clone(),
            self.native_home.clone(),
        );
        std::thread::spawn(move || {
            let command = super::call(
                &*runner,
                &super::editor::settings_args(super::editor::KEY_COMMAND),
                super::LIST_TIMEOUT,
            )
            .and_then(|t| super::editor::setting_value(&t))
            .map(|c| c.trim().to_string());
            let codelldb = command
                .as_ref()
                .is_ok_and(|c| codelldb_installed(c, home.as_deref()));
            say!(
                "issei: editor for the rust side: {} (codelldb {codelldb})",
                match &command {
                    Ok(c) if c.is_empty() => "none".to_string(),
                    Ok(c) => c.clone(),
                    Err(_) => "unreadable".to_string(),
                }
            );
            *answer.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(EditorAnswer { command, codelldb });
            asking.store(false, Ordering::SeqCst);
            wake();
        });
    }

    pub(super) fn native_answer(&self) -> Answer {
        self.native_check
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn native_editor_answer(&self) -> Option<EditorAnswer> {
        self.native_editor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The source opened again (`on_open`): an answer that was not ready -
    /// the check not ready or not answered, CodeLLDB missing - is dropped
    /// so the next frame asks again (off the UI thread, as the first
    /// time), at most once per `REASK_EVERY`; a ready one is kept for
    /// the run.
    pub(super) fn native_reask(&mut self, now: std::time::Instant) {
        if self
            .native_asked_at
            .is_some_and(|t| now.duration_since(t) < REASK_EVERY)
        {
            return;
        }
        let mut asked = false;
        if !self.native_asking.load(Ordering::SeqCst) {
            let mut a = self.native_check.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(&*a, Some(c) if !c.as_ref().is_some_and(|c| c.ready || c.state == "ready"))
            {
                *a = None;
                asked = true;
            }
        }
        if !self.native_editor_asking.load(Ordering::SeqCst) {
            let mut e = self.native_editor.lock().unwrap_or_else(|e| e.into_inner());
            if e.as_ref().is_some_and(|e| {
                !e.codelldb && e.command.as_ref().is_ok_and(|c| vscode_family(c).is_some())
            }) {
                *e = None;
                asked = true;
            }
        }
        if asked {
            say!("issei: rust side not ready: asking again");
            self.native_asked_at = Some(now);
        }
    }

    /// The route's versions now: None while Kludge's or Issei's is being
    /// read.
    pub(super) fn native_versions(&self) -> Option<Result<(), String>> {
        let kludge = if self.kludge.is_none() {
            None
        } else {
            Some(self.kludge_known()?)
        };
        let issei = match &self.version {
            super::Version::Known(Ok(Some(v)), _) => Some(*v),
            super::Version::Known(..) => None,
            _ => return None,
        };
        Some(versions(kludge.flatten(), issei))
    }

    /// The way a Debug from Pluck goes for the Rust side now.
    pub(super) fn native_way(&self) -> Way {
        way(&self.debug_editor, self.native_editor_answer().as_ref())
    }

    /// Whether a debug from Pluck goes the python + rust way through
    /// Kludge: the Kludge route (config `debug_editor`, then Issei's
    /// editor) and both versions.
    pub(super) fn native_route(&self) -> bool {
        self.native_way() == Way::Kludge && matches!(self.native_versions(), Some(Ok(())))
    }

    /// The VS Code way's editor name, with Issei `ISSEI_NATIVE` or later
    /// (Kludge plays no part there).
    fn vscode_route(&self) -> Option<String> {
        let Way::Vscode(name) = self.native_way() else {
            return None;
        };
        matches!(&self.version, super::Version::Known(Ok(Some(v)), _) if *v >= ISSEI_NATIVE)
            .then_some(name)
    }

    /// Either way that debugs both sides.
    fn both_sides(&self) -> bool {
        self.native_route() || self.vscode_route().is_some()
    }

    /// The listed app `id` of Run row `n` (a chooser id: bare, or
    /// `slug/app` for a profile across projects).
    fn row_app(&self, n: usize, id: &str) -> Option<&super::parse::App> {
        match &self.nodes.get(n)?.item {
            Item::RunProject { slug } => self.app(slug, id),
            Item::RunProfile { members, .. } => members
                .iter()
                .find(|(p, a)| a == id || format!("{p}/{a}") == id)
                .and_then(|(p, a)| self.app(p, a)),
            _ => None,
        }
    }

    /// Whether row `n` holds a native app at all (cheap: no chooser).
    fn row_has_native(&self, n: usize) -> bool {
        match &self.nodes.get(n).map(|x| &x.item) {
            Some(Item::RunProject { slug }) => self
                .projects
                .iter()
                .find(|p| &p.slug == slug)
                .is_some_and(|p| p.apps.iter().any(|a| a.enabled && a.is_native())),
            Some(Item::RunProfile { members, .. }) => members
                .iter()
                .any(|(p, a)| self.app(p, a).is_some_and(super::parse::App::is_native)),
            _ => false,
        }
    }

    /// The apps of Run row `n` a debug takes on both sides: debugged now,
    /// debugpy, and native.
    pub(super) fn native_apps(&self, n: usize) -> Vec<String> {
        if !self.row_has_native(n) {
            return Vec::new();
        }
        let apps = self.debug_apps_of(n);
        let on = self.debug_on(n, &apps);
        apps.iter()
            .filter(|a| on.contains(&a.id) && a.adapter.as_deref() == Some("debugpy"))
            .filter(|a| self.row_app(n, &a.id).is_some_and(|x| x.is_native()))
            .map(|a| a.id.clone())
            .collect()
    }

    /// Run row `n`'s hint, ` · debug python + rust` added when its debug
    /// goes that way (Kludge's, or VS Code's through CodeLLDB).
    pub(super) fn native_hint(&self, n: usize, hint: String) -> String {
        if self.row_has_native(n) && self.both_sides() && !self.native_apps(n).is_empty() {
            format!("{hint} · debug {ROUTE}")
        } else {
            hint
        }
    }

    /// A chooser row's tag for app `app` of row `row`, debugged:
    /// `debug python + rust` when it goes that way, else `debug`.
    pub(super) fn native_tag(&self, row: usize, app: &str, adapter: Option<&str>) -> String {
        let native = adapter == Some("debugpy")
            && self.both_sides()
            && self.row_app(row, app).is_some_and(|a| a.is_native());
        if native {
            format!("debug {ROUTE}")
        } else {
            "debug".into()
        }
    }

    /// The prerequisite line for Run row `n` (under it, and under its
    /// chooser): on Kludge's way Kludge's line when the Rust side is not
    /// ready; on VS Code's the CodeLLDB line while it is missing; None
    /// when ready, while asking, without an answer, or when the row's
    /// debug does not debug both sides.
    pub(super) fn native_line(&self, n: usize) -> Option<String> {
        if !self.row_has_native(n) || self.native_apps(n).is_empty() {
            return None;
        }
        if let Some(name) = self.vscode_route() {
            let e = self.native_editor_answer()?;
            return vscode_line(&name, e.codelldb);
        }
        if !self.native_route() {
            return None;
        }
        let c = self.native_answer()??;
        line(&c)
    }

    /// What Shift+Enter's footer adds for Run row `n`: the prerequisite
    /// line, or on Kludge's way which version it needs when the row has a
    /// native app and Kludge or Issei is older (the row stays as it was
    /// then). None: nothing to add (another editor, too).
    pub(super) fn native_footer(&self, n: usize) -> Option<String> {
        if !self.row_has_native(n) {
            return None;
        }
        match self.native_way() {
            Way::Vscode(_) => self.native_line(n),
            Way::Other => None,
            Way::Kludge | Way::Unknown if self.debug_editor == "editor" => None,
            Way::Kludge | Way::Unknown => match self.native_versions()? {
                Ok(()) => self.native_line(n),
                Err(why) => (!self.native_apps(n).is_empty()).then_some(why),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(json: &str) -> Check {
        parse(json).expect("the check's JSON")
    }

    #[test]
    fn the_route_needs_kludge_8_21_and_issei_7_4() {
        assert_eq!(versions(Some((8, 21, 0)), Some((7, 4, 0))), Ok(()));
        assert_eq!(versions(Some((9, 0, 0)), Some((8, 0, 1))), Ok(()));
        assert_eq!(
            versions(Some((8, 20, 1)), Some((7, 4, 0))),
            Err("Kludge 8.21.0 debugs the Rust side too (this is 8.20.1)".into())
        );
        assert_eq!(
            versions(None, Some((7, 4, 0))),
            Err("Kludge 8.21.0 debugs the Rust side too (not installed)".into())
        );
        assert_eq!(
            versions(Some((8, 21, 0)), Some((7, 3, 0))),
            Err("the Rust side needs Issei 7.4.0 (this is 7.3.0)".into())
        );
    }

    #[test]
    fn each_state_gives_its_line_and_ready_none() {
        let ready = check(
            r#"{"ready":true,"state":"ready","adapter":"/opt/homebrew/opt/llvm/bin/lldb-dap","from":"PATH","line":"rust debugging: ready (lldb-dap from PATH)","install":null,"blocked":null}"#,
        );
        assert!(ready.ready);
        assert_eq!(line(&ready), None);
        let will = check(
            r#"{"ready":false,"state":"will-install","adapter":null,"from":null,"line":"rust debugging: lldb-dap will be installed on first debug (brew install lldb)","install":"brew install lldb","blocked":null}"#,
        );
        assert_eq!(
            line(&will).as_deref(),
            Some("rust debugging: lldb-dap will be installed on first debug (brew install lldb)")
        );
        // Kludge's words of another release: the line still says it.
        let other = Check {
            state: "will-install".into(),
            line: "lldb-dap is installed on the first debug".into(),
            install: None,
            ..Check::default()
        };
        assert_eq!(
            line(&other).as_deref(),
            Some("rust debugging: lldb-dap will be installed on first debug (brew install lldb)")
        );
        let blocked = check(
            r#"{"ready":false,"state":"blocked","line":"rust debugging is off: run `sudo DevToolsSecurity -enable` once (macOS asks before a debugger may attach)","install":null,"blocked":"developer-mode"}"#,
        );
        assert_eq!(
            line(&blocked).as_deref(),
            Some(
                "rust debugging is off: run `sudo DevToolsSecurity -enable` once (macOS asks before a debugger may attach)"
            )
        );
        let ask = check(
            r#"{"ready":false,"state":"ask-install","line":"rust debugging needs lldb-dap: <leader> d m installs it (brew install lldb, 1.2 GB)\nmore","install":"brew install lldb"}"#,
        );
        assert_eq!(
            line(&ask).as_deref(),
            Some(
                "rust debugging needs lldb-dap: <leader> d m installs it (brew install lldb, 1.2 GB)"
            )
        );
        let bare = check(r#"{"ready":false,"state":"not-installed"}"#);
        assert_eq!(
            line(&bare).as_deref(),
            Some("rust debugging: not-installed")
        );
    }

    /// A stand-in `kludge` on a scratch folder, run as the real one is
    /// (`cli::Bin`: its own process, stdout read whatever the exit code).
    fn stand_in(name: &str, body: &str) -> cli::Bin {
        let d =
            std::env::temp_dir().join(format!("pluck-test-native-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("kludge");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        cli::Bin(p)
    }

    #[test]
    fn the_check_is_read_from_a_real_process_whatever_its_exit() {
        let json = r#"{"ready":false,"state":"will-install","adapter":null,"from":null,"line":"rust debugging: lldb-dap will be installed on first debug (brew install lldb)","install":"brew install lldb","blocked":null}"#;
        // Exit 1: not ready, the JSON on stdout (a stderr line beside it).
        let k = stand_in(
            "exit1",
            &format!(
                "[ \"$*\" = 'debug --native-check --json' ] || exit 9\n\
                 echo 'kludge: debug: the store: none' >&2\nprintf '%s\\n' '{json}'\nexit 1"
            ),
        );
        let c = ask(&k, Duration::from_secs(10)).expect("an answer on exit 1");
        assert_eq!(c.state, "will-install");
        assert_eq!(
            line(&c).as_deref(),
            Some("rust debugging: lldb-dap will be installed on first debug (brew install lldb)")
        );
        // Exit 0: ready.
        let k = stand_in(
            "exit0",
            r#"printf '%s\n' '{"ready":true,"state":"ready","line":"rust debugging: ready (lldb-dap from PATH)"}'"#,
        );
        assert_eq!(
            ask(&k, Duration::from_secs(10)).map(|c| c.ready),
            Some(true)
        );
        // Exit 2 (a Kludge without the flag: its usage), any other exit,
        // and a check that never ends: no answer, in the time given.
        let k = stand_in(
            "exit2",
            "echo 'kludge: unknown flag --native-check' >&2; exit 2",
        );
        assert_eq!(ask(&k, Duration::from_secs(10)), None);
        let k = stand_in("exit3", &format!("printf '%s\\n' '{json}'; exit 3"));
        assert_eq!(ask(&k, Duration::from_secs(10)), None);
        let k = stand_in("slow", "exec sleep 30");
        let t = std::time::Instant::now();
        assert_eq!(ask(&k, Duration::from_millis(300)), None);
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    }

    #[test]
    fn anything_but_the_checks_json_is_no_answer() {
        for text in [
            "",
            "rust debugging: ready",
            "[]",
            "{}",
            "{\"ready\": tru",
            "null",
        ] {
            assert_eq!(parse(text), None, "{text:?}");
        }
        // Fields Pluck does not read, and a field of another shape it
        // does not need, never lose the answer.
        let c = check(r#"{"state":"off","line":"off","ready":false,"new":{"x":1}}"#);
        assert_eq!(c.state, "off");
    }
}
