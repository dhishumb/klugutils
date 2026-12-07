//! Tatami's workspaces and windows (decisions 7 and 8 of the notes/Tatami
//! plan): the list Tatami's `Alt+o` overview shows, every workspace by
//! name on every monitor with its windows under it, from the user's own
//! tiling window manager's CLI.
//!
//! `tatami list-workspaces --all --json` gives the workspaces (empty ones
//! included: a workspace is made and named by hand, and kept), `tatami
//! list-windows --all --json` the windows, `tatami list-monitors --json`
//! the monitor names and order; all run on entry and every 2 s while the
//! source is open (like Processes), on a worker thread (3.31.3, "plucks
//! interface is feeling a little choppy": they took up to 70 ms on the
//! drawing thread), with a short timeout so a wedged daemon cannot leave
//! the list stale for long. Enter on a workspace is `tatami workspace
//! <name>`. Tatami takes a window id only on `focus`, so every window
//! action is `focus --window-id H` and then the follow-up (`close`,
//! `move-node-to-workspace <name>`), run off the UI thread after the panel
//! has hidden. Moving a window is a pick by name: Ctrl+m on it lists the
//! workspaces (`start_move`), typing narrows them, Enter moves it there.
//! A name no workspace has (nothing left in the list) makes it: Tatami's
//! `move-node-to-workspace <name>` creates and moves in one command, so
//! the move cannot leave an empty workspace behind; `rename-workspace
//! <name> <name>` then keeps it, as Tatami's own overview does.
//!
//! The workspaces themselves (Unreleased): Ctrl+n makes one
//! (`workspace-new <name>`), Ctrl+r renames the highlighted one
//! (`rename-workspace <old> <new>`), Ctrl+Backspace twice deletes it
//! (`delete-workspace <name>`). A name is checked here by Tatami's own
//! rules first (`check_workspace_name`); the command runs on a worker
//! thread with the panel up, and Tatami's answer, or its refusal in its
//! own words, is the footer's line.
//!
//! macOS only: elsewhere `detect` finds nothing and the source is absent.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::cli::Armed;
use super::{Action, Source, SourceId};
use crate::app::Row;

/// What happens after `tatami focus --window-id H`, or instead of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TatamiThen {
    /// Nothing more: Enter on a window.
    Focus,
    /// `close`: Ctrl+Backspace.
    Close,
    /// `move-node-to-workspace <name>`: Enter on a workspace while the
    /// window is being moved (Ctrl+m).
    ToWorkspace(String),
    /// `move-node-to-workspace <name>` to a name no workspace has (Tatami
    /// makes it on the way), then `rename-workspace <name> <name>` to
    /// keep it: Enter on a new name while the window is being moved.
    ToNewWorkspace(String),
    /// `workspace <name>` alone, no window focused first: Enter on a
    /// workspace.
    ShowWorkspace(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win {
    pub handle: u64,
    pub app: String,
    pub title: String,
    pub workspace: String,
    /// The monitor's name (`CQ32G4`), or its uuid when unknown.
    pub monitor: String,
    /// Tatami's monitor index (1 = main); unknown monitors sort last.
    pub monitor_index: u32,
    pub focused: bool,
    pub minimized: bool,
}

/// A workspace: its name (unique across the desk), where it lives, and
/// whether its monitor shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Space {
    pub name: String,
    /// The monitor's name, or its uuid when unknown.
    pub monitor: String,
    pub monitor_index: u32,
    pub windows: usize,
    pub visible: bool,
    /// Shown on the monitor Tatami acts on.
    pub focused: bool,
}

/// One listing: the workspaces in Tatami's order (by monitor, then by
/// name) and the windows. A Tatami from before named workspaces lists
/// its workspaces too; an empty `spaces` (a test's fake) lists the
/// windows alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub spaces: Vec<Space>,
    pub wins: Vec<Win>,
}

impl Listing {
    /// Windows only (no workspace rows): a test's fake.
    #[cfg(test)]
    pub fn windows(wins: Vec<Win>) -> Listing {
        Listing {
            spaces: Vec::new(),
            wins,
        }
    }
}

/// Row ids at and above this are workspaces (`WORKSPACE_ROW | index`);
/// a window's id is its handle, a window server number far below it.
pub const WORKSPACE_ROW: u64 = 1 << 62;

/// A row id that stands for a workspace, not a window.
pub fn is_workspace_row(id: u64) -> bool {
    id & WORKSPACE_ROW != 0
}

#[derive(Deserialize)]
struct WireWin {
    app: String,
    #[serde(default)]
    title: String,
    handle: u64,
    #[serde(default)]
    workspace: String,
    #[serde(default)]
    monitor: String,
    #[serde(default)]
    focused: bool,
    #[serde(default)]
    minimized: bool,
}

#[derive(Deserialize)]
struct WireMonitor {
    index: u32,
    name: String,
    uuid: String,
    /// The name the user gave it (`tatami rename-monitor`, Tatami 1.12),
    /// absent or null when it has none.
    #[serde(default)]
    given_name: Option<String>,
}

impl WireMonitor {
    /// What to call it: the given name when it has one, else its own.
    fn label(&self) -> String {
        self.given_name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(&self.name)
            .to_string()
    }
}

#[derive(Deserialize)]
struct WireSpace {
    name: String,
    #[serde(default)]
    monitor: String,
    #[serde(default)]
    monitor_index: Option<u32>,
    #[serde(default)]
    windows: usize,
    #[serde(default)]
    visible: bool,
    #[serde(default)]
    focused: bool,
}

/// Workspace names sort numerically when they are numbers (`2` before
/// `10`), and after the numbers by name otherwise.
fn workspace_key(ws: &str) -> (u8, u64, String) {
    match ws.parse::<u64>() {
        Ok(n) => (0, n, String::new()),
        Err(_) => (1, 0, ws.to_string()),
    }
}

/// The windows from `list-windows --all --json`, named and ordered by
/// `list-monitors --json` (None: monitor names unknown): monitor index,
/// then workspace, then Tatami's own order.
pub fn parse(windows: &str, monitors: Option<&str>) -> Result<Vec<Win>, String> {
    let wire: Vec<WireWin> =
        serde_json::from_str(windows).map_err(|e| format!("tatami list-windows: {e}"))?;
    let mons: Vec<WireMonitor> = monitors
        .and_then(|m| serde_json::from_str(m).ok())
        .unwrap_or_default();
    let mut wins: Vec<Win> = wire
        .into_iter()
        .map(|w| {
            let mon = mons.iter().find(|m| m.uuid == w.monitor);
            Win {
                handle: w.handle,
                app: w.app,
                title: w.title,
                workspace: w.workspace,
                monitor: mon.map_or(w.monitor.clone(), WireMonitor::label),
                monitor_index: mon.map_or(u32::MAX, |m| m.index),
                focused: w.focused,
                minimized: w.minimized,
            }
        })
        .collect();
    // Stable: Tatami's order within a workspace is kept.
    wins.sort_by(|a, b| {
        (a.monitor_index, workspace_key(&a.workspace))
            .cmp(&(b.monitor_index, workspace_key(&b.workspace)))
    });
    Ok(wins)
}

/// The workspaces from `list-workspaces --all --json`, monitors named by
/// `list-monitors --json`; Tatami's order (monitor left to right, then
/// its own order of names) is kept.
pub fn parse_spaces(spaces: &str, monitors: Option<&str>) -> Result<Vec<Space>, String> {
    let wire: Vec<WireSpace> =
        serde_json::from_str(spaces).map_err(|e| format!("tatami list-workspaces: {e}"))?;
    let mons: Vec<WireMonitor> = monitors
        .and_then(|m| serde_json::from_str(m).ok())
        .unwrap_or_default();
    let mut out: Vec<Space> = wire
        .into_iter()
        .map(|s| {
            let mon = mons.iter().find(|m| m.uuid == s.monitor);
            Space {
                name: s.name,
                monitor: mon.map_or(s.monitor.clone(), WireMonitor::label),
                monitor_index: mon.map(|m| m.index).or(s.monitor_index).unwrap_or(u32::MAX),
                windows: s.windows,
                visible: s.visible,
                focused: s.focused,
            }
        })
        .collect();
    out.sort_by_key(|s| s.monitor_index);
    Ok(out)
}

/// The first `tatami` that `is_exe` accepts among `$PATH`'s directories,
/// `~/.local/bin`, `/opt/homebrew/bin` and `/usr/local/bin` (launchd gives
/// the daemon a minimal PATH, so the usual install places are tried too).
pub fn find_binary(
    path_var: Option<&OsStr>,
    home: Option<&Path>,
    is_exe: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = path_var
        .map(|p| std::env::split_paths(p).map(|d| d.join("tatami")).collect())
        .unwrap_or_default();
    if let Some(h) = home {
        candidates.push(h.join(".local/bin/tatami"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/tatami"));
    candidates.push(PathBuf::from("/usr/local/bin/tatami"));
    candidates.into_iter().find(|c| is_exe(c))
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        false
    }
}

/// The `tatami` CLI, looked up once per run. Always None off macOS.
pub fn detect() -> Option<PathBuf> {
    static BIN: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        let found = find_binary(
            std::env::var_os("PATH").as_deref(),
            home.as_deref(),
            is_executable,
        );
        match &found {
            Some(p) => say!("tatami: found {}", p.display()),
            None => say!(
                "tatami: no tatami CLI in PATH, ~/.local/bin, /opt/homebrew/bin or /usr/local/bin; \
                 the Tatami source is off"
            ),
        }
        found
    })
    .clone()
}

/// How long a listing may take before the panel gives up on it.
const LIST_TIMEOUT: Duration = Duration::from_millis(800);
/// How long an action (focus, close, move) may take.
const ACT_TIMEOUT: Duration = Duration::from_secs(3);

/// Run `bin args…`; its stdout, or the footer's reason it failed.
fn run(bin: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("tatami: {e}"))?;
    // Read both pipes on threads so a large listing cannot fill a pipe
    // and stall the child while we wait for it.
    let pipe = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = pipe(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let err = pipe(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("tatami did not answer".into());
            }
            Err(e) => return Err(format!("tatami: {e}")),
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    if status.success() {
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    } else {
        Err(failure_text(&String::from_utf8_lossy(&stderr)))
    }
}

/// The footer's line for a failed command: `tatami is not running` when
/// it could not reach its daemon (or said nothing), else its stderr's
/// first line.
pub fn failure_text(stderr: &str) -> String {
    let first = stderr.lines().map(str::trim).find(|l| !l.is_empty());
    match first {
        None => "tatami is not running".into(),
        Some(l) if l.contains("cannot connect") => "tatami is not running".into(),
        Some(l) => l.to_string(),
    }
}

/// Runs `tatami args…` (`ACT_TIMEOUT`): the CLI, or a test's fake. Its
/// stdout, or the failure's line (`failure_text`: Tatami's own words).
pub type Cli = Arc<dyn Fn(&[String]) -> Result<String, String> + Send + Sync>;

/// `bin` as a `Cli`.
fn cli_of(bin: PathBuf) -> Cli {
    Arc::new(move |args: &[String]| {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        run(&bin, &a, ACT_TIMEOUT)
    })
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// Focus window `handle`, then the follow-up; or, for a workspace, show
/// it. Blocking; run it on a thread once the panel has hidden. Returns
/// the log line.
pub fn act(cli: &Cli, handle: u64, then: TatamiThen) -> String {
    let msg = match then {
        TatamiThen::ShowWorkspace(name) => match cli(&strings(&["workspace", &name])) {
            Ok(_) => format!("tatami: workspace {name}"),
            Err(e) => format!("tatami: workspace {name} failed: {e}"),
        },
        then => focus_then(cli, handle, then),
    };
    say!("{msg}");
    msg
}

fn focus_then(cli: &Cli, handle: u64, then: TatamiThen) -> String {
    let id = handle.to_string();
    if let Err(e) = cli(&strings(&["focus", "--window-id", &id])) {
        return format!("tatami: focus {handle} failed: {e}");
    }
    // Each runs only when the one before it did.
    let follow: Vec<Vec<String>> = match &then {
        TatamiThen::Focus | TatamiThen::ShowWorkspace(_) => Vec::new(),
        TatamiThen::Close => vec![strings(&["close"])],
        TatamiThen::ToWorkspace(name) => vec![strings(&["move-node-to-workspace", name])],
        // One command makes the workspace and moves the window, so a
        // failure leaves nothing made; the keep after it is what Tatami's
        // overview gives a workspace named there (a workspace made by
        // the move alone goes once it is empty).
        TatamiThen::ToNewWorkspace(name) => vec![
            strings(&["move-node-to-workspace", name]),
            strings(&["rename-workspace", name, name]),
        ],
    };
    let mut done = vec![format!("focus {handle}")];
    for args in follow {
        let line = args.join(" ");
        if let Err(e) = cli(&args) {
            let mut msg = format!("tatami: {}, {line} failed: {e}", done.join(", "));
            if let TatamiThen::ToNewWorkspace(name) = &then
                && done.len() > 1
            {
                msg.push_str(&format!(
                    " ({name} holds the window but is not kept: it goes once empty)"
                ));
            }
            return msg;
        }
        done.push(line);
    }
    format!("tatami: {}", done.join(", "))
}

/// The longest workspace name, in characters (Tatami's
/// `WORKSPACE_NAME_MAX`).
pub const WORKSPACE_NAME_MAX: usize = 32;

/// Why `name` cannot name a workspace, if it cannot: Tatami's own rules
/// and words (`tatami_protocol::check_workspace_name`, copied: Pluck
/// does not build against Tatami). One word a key binding and the CLI
/// can pass as it is: no spaces, no `;`, not starting with `-`, not
/// `next` or `prev`, at most 32 characters.
pub fn check_workspace_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("a workspace needs a name".into());
    }
    if name.chars().count() > WORKSPACE_NAME_MAX {
        return Err(format!(
            "`{name}` is longer than {WORKSPACE_NAME_MAX} characters"
        ));
    }
    if name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("`{name}`: a workspace name has no spaces"));
    }
    if name.contains(';') {
        return Err(format!("`{name}`: a workspace name has no `;`"));
    }
    if name.starts_with('-') {
        return Err(format!("`{name}`: a workspace name cannot start with -"));
    }
    if name == "next" || name == "prev" {
        return Err(format!(
            "`{name}` is a word of `workspace` (next, prev); pick another name"
        ));
    }
    Ok(())
}

/// A workspace command (`workspace-new`, `rename-workspace`,
/// `delete-workspace`) run to its end: the footer's line, Tatami's
/// answer or its refusal as it words it. Blocking; run it on a thread.
pub fn run_command(cli: &Cli, args: &[String]) -> String {
    let line = args.join(" ");
    let msg = match cli(args) {
        Ok(out) => match out.lines().map(str::trim).find(|l| !l.is_empty()) {
            Some(said) => said.to_string(),
            None => format!("tatami {line}: done"),
        },
        Err(e) => e,
    };
    say!("tatami: {line}: {msg}");
    msg
}

/// What the name typed in the search field is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Naming {
    /// Ctrl+n: a new workspace.
    New,
    /// Ctrl+r: workspace `.0`'s new name.
    Rename(String),
}

/// Ctrl+Backspace on a workspace: the first press asks, the second runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    /// The footer's line asking for the second press.
    Ask(String),
    /// The command to run.
    Run(Vec<String>),
}

/// The workspaces and windows from `list-workspaces`, `list-windows` and
/// `list-monitors`. Blocking (up to 70 ms; `LIST_TIMEOUT` each); run on a
/// worker thread. A failed workspace listing leaves the windows alone in
/// the list rather than nothing.
pub fn list(bin: &Path) -> Result<Listing, String> {
    let w = run(bin, &["list-windows", "--all", "--json"], LIST_TIMEOUT)?;
    let m = run(bin, &["list-monitors", "--json"], LIST_TIMEOUT).ok();
    let s = run(bin, &["list-workspaces", "--all", "--json"], LIST_TIMEOUT).ok();
    Ok(Listing {
        spaces: s
            .and_then(|s| parse_spaces(&s, m.as_deref()).ok())
            .unwrap_or_default(),
        wins: parse(&w, m.as_deref())?,
    })
}

/// What lists the workspaces and windows: `list` on the CLI, or a test's
/// fake.
pub type Lister = Arc<dyn Fn() -> Result<Listing, String> + Send + Sync>;

/// A window being moved (Ctrl+m): its handle and app, for the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Moving {
    handle: u64,
    app: String,
    from: String,
}

pub struct TatamiSource {
    listing: Listing,
    /// Why the last listing failed (`tatami is not running`), for the footer.
    error: Option<String>,
    lister: Lister,
    /// What every action and workspace command runs through.
    cli: Cli,
    /// The window Ctrl+m is moving: the rows are the workspaces to pick.
    moving: Option<Moving>,
    /// What a name being typed is for (Ctrl+n, Ctrl+r).
    naming: Option<Naming>,
    /// Ctrl+Backspace on a workspace, waiting for its second press.
    armed: Armed,
}

impl TatamiSource {
    pub fn new(bin: PathBuf) -> TatamiSource {
        let b = bin.clone();
        TatamiSource {
            cli: cli_of(bin),
            listing: Listing::default(),
            error: None,
            lister: Arc::new(move || list(&b)),
            moving: None,
            naming: None,
            armed: Armed::default(),
        }
    }

    /// The given windows, which every refresh lists again (no CLI).
    #[cfg(test)]
    pub fn with_windows(wins: Vec<Win>) -> TatamiSource {
        TatamiSource::with_listing(Listing::windows(wins))
    }

    /// The given workspaces and windows, listed again by every refresh.
    #[cfg(test)]
    pub fn with_listing(listing: Listing) -> TatamiSource {
        let again = listing.clone();
        TatamiSource {
            cli: cli_of(PathBuf::from("/nonexistent/tatami")),
            listing,
            error: None,
            lister: Arc::new(move || Ok(again.clone())),
            moving: None,
            naming: None,
            armed: Armed::default(),
        }
    }

    /// A refresh's lister in place of the CLI (a test's fake).
    #[cfg(test)]
    pub fn set_lister(&mut self, lister: Lister) {
        self.lister = lister;
    }

    /// The commands' runner in place of the CLI (a test's fake).
    #[cfg(test)]
    pub fn set_cli(&mut self, cli: Cli) {
        self.cli = cli;
    }

    /// The command half of a refresh, for a worker thread.
    pub fn lister(&self) -> Lister {
        self.lister.clone()
    }

    /// What actions and workspace commands run through, for a thread.
    pub fn cli(&self) -> Cli {
        self.cli.clone()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Take a refresh's result. On failure the list is emptied and the
    /// reason kept for the footer (logged once per change of reason).
    pub fn apply(&mut self, listed: Result<Listing, String>) {
        match listed {
            Ok(listing) => {
                self.listing = listing;
                self.error = None;
            }
            Err(e) => {
                if self.error.as_deref() != Some(e.as_str()) {
                    say!("tatami: {e}");
                }
                self.listing = Listing::default();
                self.error = Some(e);
            }
        }
    }

    /// Ctrl+m on window `handle`: the rows become the workspaces to move
    /// it to. False for a row that is not a window.
    pub fn start_move(&mut self, handle: u64) -> bool {
        let Some(w) = self.listing.wins.iter().find(|w| w.handle == handle) else {
            return false;
        };
        self.moving = Some(Moving {
            handle,
            app: w.app.clone(),
            from: w.workspace.clone(),
        });
        true
    }

    /// Back to the list (Esc, a pick, the source opened again). Whether a
    /// move was under way.
    pub fn cancel_move(&mut self) -> bool {
        self.moving.take().is_some()
    }

    /// The app of the window being moved, for the footer.
    pub fn moving_app(&self) -> Option<&str> {
        self.moving.as_ref().map(|m| m.app.as_str())
    }

    /// Enter with `typed` while a window is moved and no workspace is
    /// left in the list: a new workspace by that name, the window moved
    /// there; or why the name cannot be one (Tatami's words). None when
    /// no window is being moved.
    pub fn move_to_new(&self, typed: &str) -> Option<Result<Action, String>> {
        let m = self.moving.as_ref()?;
        let name = typed.trim();
        Some(check_workspace_name(name).map(|()| Action::Tatami {
            handle: m.handle,
            then: TatamiThen::ToNewWorkspace(name.to_string()),
        }))
    }

    /// The empty move list's line: what Enter does with what is typed.
    pub fn move_to_new_line(&self, typed: &str) -> Option<String> {
        let app = self.moving_app()?;
        let name = typed.trim();
        if name.is_empty() {
            return Some("No workspaces.".into());
        }
        Some(match check_workspace_name(name) {
            Ok(()) => format!("Enter: a new workspace {name}, {app} moved there"),
            Err(e) => e,
        })
    }

    /// The workspace a row stands for (a workspace's row, not a window's).
    pub fn workspace_of(&self, row: &Row) -> Option<&str> {
        let Row::Line {
            source: SourceId::Tatami,
            id,
            ..
        } = row
        else {
            return None;
        };
        if !is_workspace_row(*id) {
            return None;
        }
        self.listing
            .spaces
            .get((*id & !WORKSPACE_ROW) as usize)
            .map(|s| s.name.as_str())
    }

    /// Ctrl+n: a name is typed for a new workspace from now on.
    pub fn begin_new(&mut self) {
        self.armed.clear();
        self.naming = Some(Naming::New);
    }

    /// Ctrl+r on a workspace's row: a new name is typed for it from now
    /// on; its name now, to start the field with. None on another row.
    pub fn begin_rename(&mut self, row: &Row) -> Option<String> {
        let name = self.workspace_of(row)?.to_string();
        self.armed.clear();
        self.naming = Some(Naming::Rename(name.clone()));
        Some(name)
    }

    /// The search field's hint while a name is typed.
    pub fn naming_hint(&self) -> Option<String> {
        Some(match self.naming.as_ref()? {
            Naming::New => "New workspace, on the monitor Tatami calls current (the pointer's): \
                            its name, then Enter"
                .into(),
            Naming::Rename(old) => format!("Rename workspace {old}: its new name, then Enter"),
        })
    }

    /// The footer while a name is typed.
    pub fn naming_keys(&self) -> Option<String> {
        Some(match self.naming.as_ref()? {
            Naming::New => "Enter make it (and show it)   Esc cancel".into(),
            Naming::Rename(_) => "Enter rename   Esc cancel".into(),
        })
    }

    /// Enter on the name typed: the command to run, or why the name
    /// cannot be one (Tatami's words; the field stays for another try).
    /// None when no name was being typed.
    pub fn finish_naming(&mut self, typed: &str) -> Option<Result<Vec<String>, String>> {
        let name = typed.trim();
        let args = match self.naming.as_ref()? {
            Naming::New => strings(&["workspace-new", name]),
            Naming::Rename(old) => strings(&["rename-workspace", old, name]),
        };
        if let Err(e) = check_workspace_name(name) {
            return Some(Err(e));
        }
        self.naming = None;
        Some(Ok(args))
    }

    /// Esc while a name is typed. Whether one was.
    pub fn cancel_naming(&mut self) -> bool {
        self.naming.take().is_some()
    }

    /// Ctrl+Backspace on a workspace's row: the first press asks, a
    /// second within `cli::CONFIRM` runs `delete-workspace <name>`
    /// (Tatami refuses one with windows, or a monitor's only one, and
    /// says so). None on another row.
    pub fn delete_press(&mut self, row: &Row) -> Option<Press> {
        let name = self.workspace_of(row)?.to_string();
        Some(if self.armed.confirm(format!("delete {name}")) {
            Press::Run(strings(&["delete-workspace", &name]))
        } else {
            Press::Ask(format!(
                "Ctrl+Backspace again within 3 s to delete workspace {name}"
            ))
        })
    }

    fn space_row(&self, i: usize, s: &Space) -> Row {
        let hint = match &self.moving {
            Some(m) if m.from == s.name => format!("{}   the window is here", s.monitor),
            Some(m) => format!("{}   move {} here", s.monitor, m.app),
            None => space_hint(s),
        };
        Row::Line {
            source: SourceId::Tatami,
            text: s.name.clone(),
            hint,
            id: WORKSPACE_ROW | i as u64,
        }
    }

    fn win_row(w: &Win) -> Row {
        Row::Line {
            source: SourceId::Tatami,
            text: w.app.clone(),
            hint: hint(w),
            id: w.handle,
        }
    }
}

/// `s` cut to `n` characters, with an ellipsis when it was longer.
fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n).collect();
        t.push('…');
        t
    }
}

/// The dim part of a row: the title (unless it only repeats the app),
/// `<workspace> · <monitor>`, and `focused` or `minimized`.
fn hint(w: &Win) -> String {
    let mut parts = Vec::new();
    let title = w.title.trim();
    if !title.is_empty() && title != w.app {
        parts.push(truncate(title, 48));
    }
    parts.push(format!("{} · {}", w.workspace, w.monitor));
    if w.focused {
        parts.push("focused".into());
    }
    if w.minimized {
        parts.push("minimized".into());
    }
    parts.join("   ")
}

/// A workspace row's dim part: `workspace · <monitor>`, its window count,
/// and `shown` when its monitor shows it.
fn space_hint(s: &Space) -> String {
    let mut parts = vec![format!("workspace · {}", s.monitor)];
    parts.push(match s.windows {
        0 => "empty".to_string(),
        1 => "1 window".to_string(),
        n => format!("{n} windows"),
    });
    if s.visible {
        parts.push("shown".into());
    }
    parts.join("   ")
}

impl Source for TatamiSource {
    fn id(&self) -> SourceId {
        SourceId::Tatami
    }

    /// "Windows" on the main menu (3.22.0, System › Windows).
    fn name(&self) -> &str {
        "Windows"
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Each workspace (by name, or monitor name) followed by its windows
    /// (by app, title, workspace or monitor name), case-insensitive
    /// substring. While a window is moved, the workspaces alone.
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        let space_hit = |s: &Space| [&s.name, &s.monitor].iter().any(|t| super::matches(t, &q));
        let win_hit = |w: &Win| {
            [&w.app, &w.title, &w.workspace, &w.monitor]
                .iter()
                .any(|t| super::matches(t, &q))
        };
        let spaces = &self.listing.spaces;
        if self.moving.is_some() {
            return spaces
                .iter()
                .enumerate()
                .filter(|(_, s)| space_hit(s))
                .map(|(i, s)| self.space_row(i, s))
                .collect();
        }
        let mut rows = Vec::new();
        let mut placed = vec![false; self.listing.wins.len()];
        for (i, s) in spaces.iter().enumerate() {
            if space_hit(s) {
                rows.push(self.space_row(i, s));
            }
            for (j, w) in self.listing.wins.iter().enumerate() {
                if !placed[j] && w.workspace == s.name && w.monitor_index == s.monitor_index {
                    placed[j] = true;
                    if win_hit(w) {
                        rows.push(Self::win_row(w));
                    }
                }
            }
        }
        // Windows no workspace listed (none, from a fake or an old list).
        for (j, w) in self.listing.wins.iter().enumerate() {
            if !placed[j] && win_hit(w) {
                rows.push(Self::win_row(w));
            }
        }
        rows
    }

    fn activate(&self, row: &Row) -> Action {
        let Row::Line {
            source: SourceId::Tatami,
            id,
            ..
        } = row
        else {
            return Action::Nothing;
        };
        if !is_workspace_row(*id) {
            return Action::Tatami {
                handle: *id,
                then: TatamiThen::Focus,
            };
        }
        let Some(s) = self.listing.spaces.get((*id & !WORKSPACE_ROW) as usize) else {
            return Action::Nothing;
        };
        match &self.moving {
            Some(m) => Action::Tatami {
                handle: m.handle,
                then: TatamiThen::ToWorkspace(s.name.clone()),
            },
            None => Action::Tatami {
                handle: 0,
                then: TatamiThen::ShowWorkspace(s.name.clone()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real `tatami list-windows --all --json` output (2026-10-28), cut
    /// to five windows and reordered so the sort has work to do.
    const WINDOWS: &str = r#"[
  {"app": "Code", "bundle_id": "com.microsoft.VSCode", "focused": false,
   "frame": {"h": 1064.0, "w": 1904.0, "x": 7911.0, "y": 885.0},
   "handle": 1685, "kind": "tiled", "minimized": false,
   "monitor": "58CC8E92-A5DA-4588-8A89-B4E55C880FDF", "title": "lib.rs — cfaas", "workspace": "1"},
  {"app": "Google Chrome", "bundle_id": "com.google.Chrome", "focused": false,
   "frame": {"h": 1064.0, "w": 1904.0, "x": -391.0, "y": 1039.0},
   "handle": 6738, "kind": "tiled", "minimized": false,
   "monitor": "58CA03AD-C7DB-4ADF-811B-25930FBCEFFE",
   "title": "dhishumb/hippo: proxy for agents - Google Chrome", "workspace": "2"},
  {"app": "Claude", "bundle_id": "com.anthropic.claudefordesktop", "focused": false,
   "frame": {"h": 1064.0, "w": 1043.0, "x": 1520.0, "y": 8.0},
   "handle": 326, "kind": "tiled", "minimized": false,
   "monitor": "58CA03AD-C7DB-4ADF-811B-25930FBCEFFE", "title": "Claude", "workspace": "1"},
  {"app": "Plyterm", "bundle_id": "com.dhishumb.plyterm", "focused": true,
   "frame": {"h": 1424.0, "w": 1395.0, "x": 3440.0, "y": -155.0},
   "handle": 13461, "kind": "tiled", "minimized": false,
   "monitor": "05A72D2C-7A0E-4CF0-BE7F-76B5732F9D96", "title": "ply", "workspace": "1"},
  {"app": "Preview", "bundle_id": "com.apple.Preview", "focused": false,
   "frame": {"h": 934.0, "w": 708.0, "x": 796.0, "y": 40.0},
   "handle": 13598, "kind": "tiled", "minimized": true,
   "monitor": "37D8832A-2D66-02CA-B9F7-8F30A301B230", "title": "cfb-icon.png", "workspace": "1"}
]"#;

    /// Real `tatami list-monitors --json` output (2026-10-28).
    const MONITORS: &str = r#"[
  {"focused": false, "frame": {"h": 982.0, "w": 1512.0, "x": 0.0, "y": 0.0}, "index": 1,
   "main": true, "name": "Built-in Retina Display", "uuid": "37D8832A-2D66-02CA-B9F7-8F30A301B230",
   "visible": {"h": 950.0, "w": 1512.0, "x": 0.0, "y": 32.0}, "workspace": "1"},
  {"focused": false, "frame": {"h": 1080.0, "w": 1920.0, "x": 1512.0, "y": 0.0}, "index": 2,
   "main": false, "name": "ZOWIE RL LCD (1)", "uuid": "58CA03AD-C7DB-4ADF-811B-25930FBCEFFE",
   "visible": {"h": 1080.0, "w": 1920.0, "x": 1512.0, "y": 0.0}, "workspace": "1"},
  {"focused": true, "frame": {"h": 1440.0, "w": 2560.0, "x": 3432.0, "y": -163.0}, "index": 3,
   "main": false, "name": "CQ32G4", "uuid": "05A72D2C-7A0E-4CF0-BE7F-76B5732F9D96",
   "visible": {"h": 1440.0, "w": 2560.0, "x": 3432.0, "y": -163.0}, "workspace": "1"},
  {"focused": false, "frame": {"h": 1080.0, "w": 1920.0, "x": 5992.0, "y": -163.0}, "index": 4,
   "main": false, "name": "ZOWIE RL LCD (2)", "uuid": "58CC8E92-A5DA-4588-8A89-B4E55C880FDF",
   "visible": {"h": 1080.0, "w": 1920.0, "x": 5992.0, "y": -163.0}, "workspace": "2"}
]"#;

    fn source() -> TatamiSource {
        TatamiSource::with_windows(parse(WINDOWS, Some(MONITORS)).unwrap())
    }

    fn lines(rows: &[Row]) -> Vec<(u64, String, String)> {
        rows.iter()
            .map(|r| match r {
                Row::Line { id, text, hint, .. } => (*id, text.clone(), hint.clone()),
                _ => panic!("tatami rows are lines"),
            })
            .collect()
    }

    #[test]
    fn fixture_parses_into_sorted_rows_with_hints() {
        let rows = lines(&source().rows(0, ""));
        let row = |h: u64, app: &str, hint: &str| (h, app.to_string(), hint.to_string());
        assert_eq!(
            rows,
            [
                row(
                    13598,
                    "Preview",
                    "cfb-icon.png   1 · Built-in Retina Display   minimized"
                ),
                row(326, "Claude", "1 · ZOWIE RL LCD (1)"),
                row(
                    6738,
                    "Google Chrome",
                    "dhishumb/hippo: proxy for agents - Google Chrome   2 · ZOWIE RL LCD (1)"
                ),
                row(13461, "Plyterm", "ply   1 · CQ32G4   focused"),
                row(1685, "Code", "lib.rs — cfaas   1 · ZOWIE RL LCD (2)"),
            ]
        );
    }

    #[test]
    fn a_monitor_shows_under_the_name_the_user_gave_it() {
        let mons = r#"[
  {"index": 1, "name": "DELL U2720Q", "uuid": "DELL", "given_name": "Desk left"},
  {"index": 2, "name": "Built-in Retina Display", "uuid": "LAP", "given_name": null},
  {"index": 3, "name": "LG", "uuid": "LG"}
]"#;
        let spaces = r#"[
  {"name": "web", "monitor": "DELL"},
  {"name": "mail", "monitor": "LAP"},
  {"name": "tv", "monitor": "LG"}
]"#;
        let s = parse_spaces(spaces, Some(mons)).unwrap();
        let names: Vec<&str> = s.iter().map(|s| s.monitor.as_str()).collect();
        assert_eq!(names, ["Desk left", "Built-in Retina Display", "LG"]);
    }

    #[test]
    fn query_matches_title_and_monitor_name() {
        let ids = |q: &str| {
            lines(&source().rows(0, q))
                .into_iter()
                .map(|l| l.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("HIPPO"), [6738], "title");
        assert_eq!(ids("cq32"), [13461], "monitor name");
        assert_eq!(ids("zowie"), [326, 6738, 1685]);
        assert_eq!(ids("plyterm"), [13461], "app");
    }

    #[test]
    fn activate_focuses_the_window() {
        let src = source();
        let rows = src.rows(0, "ply");
        assert_eq!(
            src.activate(&rows[0]),
            Action::Tatami {
                handle: 13461,
                then: TatamiThen::Focus
            }
        );
    }

    #[test]
    fn unknown_monitors_and_workspace_order() {
        let wins = r#"[
          {"app": "A", "handle": 1, "monitor": "X", "workspace": "10"},
          {"app": "B", "handle": 2, "monitor": "X", "workspace": "2"},
          {"app": "C", "handle": 3, "monitor": "X", "workspace": "web"}
        ]"#;
        let w = parse(wins, None).unwrap();
        assert_eq!(
            w.iter().map(|w| w.handle).collect::<Vec<_>>(),
            [2, 1, 3],
            "2 before 10, names after numbers"
        );
        assert_eq!(w[0].monitor, "X", "no monitor list: the uuid");
        assert!(parse("not json", None).is_err());
    }

    /// `tatami list-workspaces --all --json` from a Tatami with named
    /// workspaces: two monitors, `mail` and an empty `notes` on the
    /// laptop, `code` and `web` on the external one.
    const SPACES: &str = r#"[
  {"name": "mail", "monitor": "LAP", "monitor_name": "Built-in Retina Display",
   "monitor_index": 1, "visible": true, "focused": false, "windows": 1, "kept": true},
  {"name": "notes", "monitor": "LAP", "monitor_name": "Built-in Retina Display",
   "monitor_index": 1, "visible": false, "focused": false, "windows": 0, "kept": true},
  {"name": "code", "monitor": "DELL", "monitor_name": "DELL U2720Q",
   "monitor_index": 2, "visible": true, "focused": true, "windows": 1, "kept": true},
  {"name": "web", "monitor": "DELL", "monitor_name": "DELL U2720Q",
   "monitor_index": 2, "visible": false, "focused": false, "windows": 2, "kept": true}
]"#;

    const NAMED_WINDOWS: &str = r#"[
  {"app": "Mail", "handle": 11, "monitor": "LAP", "title": "Inbox", "workspace": "mail"},
  {"app": "Code", "handle": 21, "monitor": "DELL", "title": "main.rs", "workspace": "code",
   "focused": true},
  {"app": "Google Chrome", "handle": 31, "monitor": "DELL", "title": "Pull requests",
   "workspace": "web"},
  {"app": "Google Chrome", "handle": 32, "monitor": "DELL", "title": "Docs", "workspace": "web"}
]"#;

    const NAMED_MONITORS: &str = r#"[
  {"index": 1, "name": "Built-in Retina Display", "uuid": "LAP"},
  {"index": 2, "name": "DELL U2720Q", "uuid": "DELL"}
]"#;

    fn named() -> TatamiSource {
        TatamiSource::with_listing(Listing {
            spaces: parse_spaces(SPACES, Some(NAMED_MONITORS)).unwrap(),
            wins: parse(NAMED_WINDOWS, Some(NAMED_MONITORS)).unwrap(),
        })
    }

    #[test]
    fn workspaces_are_listed_by_name_with_their_windows_under_them() {
        let src = named();
        let rows = lines(&src.rows(0, ""));
        let shown: Vec<(&str, &str)> = rows
            .iter()
            .map(|(_, t, h)| (t.as_str(), h.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "mail",
                    "workspace · Built-in Retina Display   1 window   shown"
                ),
                ("Mail", "Inbox   mail · Built-in Retina Display"),
                ("notes", "workspace · Built-in Retina Display   empty"),
                ("code", "workspace · DELL U2720Q   1 window   shown"),
                ("Code", "main.rs   code · DELL U2720Q   focused"),
                ("web", "workspace · DELL U2720Q   2 windows"),
                ("Google Chrome", "Pull requests   web · DELL U2720Q"),
                ("Google Chrome", "Docs   web · DELL U2720Q"),
            ]
        );
        assert!(is_workspace_row(rows[0].0) && !is_workspace_row(rows[1].0));
        // A name finds its workspace and the windows in it.
        let hits: Vec<String> = lines(&src.rows(0, "web"))
            .into_iter()
            .map(|l| l.1)
            .collect();
        assert_eq!(hits, ["web", "Google Chrome", "Google Chrome"]);
        // Enter on a workspace shows it, by name; on a window focuses it.
        let rows = src.rows(0, "");
        assert_eq!(
            src.activate(&rows[5]),
            Action::Tatami {
                handle: 0,
                then: TatamiThen::ShowWorkspace("web".into())
            }
        );
        assert_eq!(
            src.activate(&rows[4]),
            Action::Tatami {
                handle: 21,
                then: TatamiThen::Focus
            }
        );
    }

    #[test]
    fn a_window_is_moved_to_a_workspace_picked_by_name() {
        let mut src = named();
        assert!(!src.start_move(WORKSPACE_ROW), "only a window moves");
        assert!(src.start_move(21));
        assert_eq!(src.moving_app(), Some("Code"));
        let rows = lines(&src.rows(0, ""));
        let shown: Vec<(&str, &str)> = rows
            .iter()
            .map(|(_, t, h)| (t.as_str(), h.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("mail", "Built-in Retina Display   move Code here"),
                ("notes", "Built-in Retina Display   move Code here"),
                ("code", "DELL U2720Q   the window is here"),
                ("web", "DELL U2720Q   move Code here"),
            ],
            "the workspaces alone"
        );
        let rows = src.rows(0, "we");
        assert_eq!(rows.len(), 1, "typing narrows by name");
        assert_eq!(
            src.activate(&rows[0]),
            Action::Tatami {
                handle: 21,
                then: TatamiThen::ToWorkspace("web".into())
            }
        );
        assert!(src.cancel_move());
        assert!(!src.cancel_move(), "once");
        assert_eq!(src.rows(0, "").len(), 8, "the whole list again");
    }

    #[test]
    fn an_empty_or_failed_workspace_list_leaves_the_windows() {
        // A listing with no workspaces (a fake, or `list-workspaces`
        // failing) lists the windows as before.
        let src = source();
        assert_eq!(src.rows(0, "").len(), 5);
        assert!(src.rows(0, "").iter().all(|r| match r {
            Row::Line { id, .. } => !is_workspace_row(*id),
            _ => false,
        }));
        assert!(parse_spaces("nope", None).is_err());
        let s = parse_spaces(SPACES, None).unwrap();
        assert_eq!(s[0].monitor, "LAP", "no monitor list: the uuid");
        assert_eq!(s[2].monitor_index, 2, "the index Tatami gave");
    }

    /// A fake `tatami`: every command recorded; `fail` names the verb
    /// that fails, with that stderr (worded as `run` words it).
    fn recorder(fail: Option<(&'static str, &'static str)>) -> (Cli, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let c = calls.clone();
        let cli: Cli = Arc::new(move |args: &[String]| {
            c.lock().unwrap().push(args.join(" "));
            match fail {
                Some((verb, stderr)) if args[0] == verb => Err(failure_text(stderr)),
                _ => Ok(String::new()),
            }
        });
        (cli, calls)
    }

    use std::sync::Mutex;

    #[test]
    fn workspace_names_follow_tatamis_rules_and_words() {
        // Tatami's own cases (`workspace_names_are_one_plain_word`).
        for ok in ["web", "1", "Mail", "chat-2", "été", "a.b_c"] {
            assert_eq!(check_workspace_name(ok), Ok(()), "{ok}");
        }
        for bad in [
            "",
            "my web",
            "a;b",
            "-x",
            "next",
            "prev",
            "tab\there",
            "abcdefghijklmnopqrstuvwxyz0123456",
        ] {
            assert!(check_workspace_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            check_workspace_name("abcdefghijklmnopqrstuvwxyz012345"),
            Ok(()),
            "32 characters is the most"
        );
        assert_eq!(
            check_workspace_name("my web").unwrap_err(),
            "`my web`: a workspace name has no spaces"
        );
        assert_eq!(
            check_workspace_name("next").unwrap_err(),
            "`next` is a word of `workspace` (next, prev); pick another name"
        );
    }

    #[test]
    fn a_name_typed_becomes_the_exact_command_or_is_refused_first() {
        let mut src = named();
        assert_eq!(src.finish_naming("web"), None, "no name was asked for");
        src.begin_new();
        assert!(
            src.naming_hint()
                .unwrap()
                .contains("monitor Tatami calls current")
        );
        assert_eq!(
            src.finish_naming("my web"),
            Some(Err("`my web`: a workspace name has no spaces".into()))
        );
        assert!(
            src.naming_hint().is_some(),
            "the field stays for another try"
        );
        assert_eq!(
            src.finish_naming(" chat "),
            Some(Ok(strings(&["workspace-new", "chat"])))
        );
        assert_eq!(src.naming_hint(), None, "used up");
        // Rename: on a workspace's row only, its name to start from.
        let rows = src.rows(0, "");
        assert_eq!(src.begin_rename(&rows[1]), None, "a window's row");
        assert_eq!(src.begin_rename(&rows[5]).as_deref(), Some("web"));
        assert_eq!(
            src.naming_hint().as_deref(),
            Some("Rename workspace web: its new name, then Enter")
        );
        assert_eq!(
            src.finish_naming("prev"),
            Some(Err(
                "`prev` is a word of `workspace` (next, prev); pick another name".into()
            ))
        );
        assert_eq!(
            src.finish_naming("www"),
            Some(Ok(strings(&["rename-workspace", "web", "www"])))
        );
        src.begin_new();
        assert!(src.cancel_naming());
        assert!(!src.cancel_naming());
    }

    #[test]
    fn deleting_a_workspace_asks_once_then_runs() {
        let mut src = named();
        let rows = src.rows(0, "");
        assert_eq!(src.delete_press(&rows[1]), None, "a window's row");
        assert_eq!(
            src.delete_press(&rows[2]),
            Some(Press::Ask(
                "Ctrl+Backspace again within 3 s to delete workspace notes".into()
            ))
        );
        assert_eq!(
            src.delete_press(&rows[2]),
            Some(Press::Run(strings(&["delete-workspace", "notes"])))
        );
        // Another workspace's press arms anew.
        assert!(matches!(src.delete_press(&rows[2]), Some(Press::Ask(_))));
        assert!(matches!(src.delete_press(&rows[5]), Some(Press::Ask(_))));
        assert!(matches!(src.delete_press(&rows[5]), Some(Press::Run(_))));
    }

    #[test]
    fn a_commands_answer_or_refusal_is_the_footer_line() {
        let cli: Cli = Arc::new(|args: &[String]| match args[0].as_str() {
            "workspace-new" => Ok("workspace chat on DELL U2720Q\n".into()),
            "delete-workspace" => Err(failure_text(
                "tatami: web has 2 windows; move or close them first\n",
            )),
            _ => Ok(String::new()),
        });
        assert_eq!(
            run_command(&cli, &strings(&["workspace-new", "chat"])),
            "workspace chat on DELL U2720Q"
        );
        assert_eq!(
            run_command(&cli, &strings(&["delete-workspace", "web"])),
            "tatami: web has 2 windows; move or close them first",
            "Tatami's words"
        );
        assert_eq!(
            run_command(&cli, &strings(&["rename-workspace", "a", "b"])),
            "tatami rename-workspace a b: done",
            "nothing said"
        );
    }

    #[test]
    fn a_window_moved_to_a_new_name_makes_and_keeps_it() {
        let mut src = named();
        assert_eq!(src.move_to_new("chat"), None, "no window moved");
        assert!(src.start_move(21));
        assert_eq!(src.rows(0, "chat").len(), 0, "no workspace has the name");
        assert_eq!(
            src.move_to_new_line("chat").as_deref(),
            Some("Enter: a new workspace chat, Code moved there")
        );
        assert_eq!(
            src.move_to_new_line("-x").as_deref(),
            Some("`-x`: a workspace name cannot start with -")
        );
        assert_eq!(
            src.move_to_new("-x"),
            Some(Err("`-x`: a workspace name cannot start with -".into()))
        );
        let Some(Ok(Action::Tatami { handle, then })) = src.move_to_new(" chat ") else {
            panic!("a move");
        };
        assert_eq!(
            (handle, &then),
            (21, &TatamiThen::ToNewWorkspace("chat".into()))
        );
        let (cli, calls) = recorder(None);
        assert_eq!(
            act(&cli, handle, then.clone()),
            "tatami: focus 21, move-node-to-workspace chat, rename-workspace chat chat"
        );
        assert_eq!(
            *calls.lock().unwrap(),
            [
                "focus --window-id 21",
                "move-node-to-workspace chat",
                "rename-workspace chat chat"
            ]
        );
        // The move refused: nothing was made, nothing more runs.
        let (cli, calls) = recorder(Some(("move-node-to-workspace", "tatami: no window\n")));
        assert_eq!(
            act(&cli, 21, then.clone()),
            "tatami: focus 21, move-node-to-workspace chat failed: tatami: no window"
        );
        assert_eq!(
            calls.lock().unwrap().len(),
            2,
            "no keep after a failed move"
        );
        // The keep refused: said, with what it leaves.
        let (cli, _) = recorder(Some(("rename-workspace", "tatami: recv: timed out\n")));
        assert_eq!(
            act(&cli, 21, then),
            "tatami: focus 21, move-node-to-workspace chat, rename-workspace chat chat failed: \
             tatami: recv: timed out (chat holds the window but is not kept: it goes once empty)"
        );
        // A focus that fails stops it all (as before).
        let (cli, calls) = recorder(Some(("focus", "")));
        assert_eq!(
            act(&cli, 21, TatamiThen::ToWorkspace("web".into())),
            "tatami: focus 21 failed: tatami is not running"
        );
        assert_eq!(calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn binary_lookup_order_and_absence() {
        let path = std::env::join_paths(["/a", "/b"]).unwrap();
        let home = Path::new("/Users/me");
        let only = |want: &'static str| move |p: &Path| p == Path::new(want);
        assert_eq!(
            find_binary(Some(&path), Some(home), only("/b/tatami")),
            Some(PathBuf::from("/b/tatami"))
        );
        assert_eq!(
            find_binary(None, Some(home), only("/Users/me/.local/bin/tatami")),
            Some(PathBuf::from("/Users/me/.local/bin/tatami")),
            "launchd's PATH lacks ~/.local/bin"
        );
        assert_eq!(
            find_binary(Some(&path), Some(home), only("/usr/local/bin/tatami")),
            Some(PathBuf::from("/usr/local/bin/tatami"))
        );
        assert_eq!(find_binary(Some(&path), Some(home), |_| false), None);
    }

    #[test]
    fn failures_read_as_not_running_or_the_first_stderr_line() {
        assert_eq!(
            failure_text(
                "tatami: cannot connect to tatamid at /x/sock: No such file\nIs the daemon running?"
            ),
            "tatami is not running"
        );
        assert_eq!(failure_text(""), "tatami is not running");
        assert_eq!(
            failure_text("\ntatami: unknown command `x`\n"),
            "tatami: unknown command `x`"
        );
    }
}
