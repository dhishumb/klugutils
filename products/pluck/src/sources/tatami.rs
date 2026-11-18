//! Tatami's windows (decisions 7 and 8 of the notes/Tatami plan): the list
//! Tatami's `Alt+o` overview shows, every window on every monitor and
//! workspace, from the user's own tiling window manager's CLI.
//!
//! `tatami list-windows --all --json` gives the windows, `tatami
//! list-monitors --json` the monitor names and order; both run on entry
//! and every 2 s while the source is open (like Processes), on a worker
//! thread (3.31.3, "plucks interface is feeling a little choppy": they
//! took up to 70 ms on the drawing thread), with a short timeout so a
//! wedged daemon cannot leave the list stale for long. Tatami takes a
//! window id only on `focus`, so every action is `focus --window-id H`
//! and then the follow-up (`close`, `move-node-to-workspace N`), run off
//! the UI thread after the panel has hidden.
//!
//! macOS only: elsewhere `detect` finds nothing and the source is absent.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::{Action, Source, SourceId};
use crate::app::Row;

/// What happens after `tatami focus --window-id H`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TatamiThen {
    /// Nothing more: Enter.
    Focus,
    /// `close`: Ctrl+Backspace.
    Close,
    /// `move-node-to-workspace N`: Ctrl+1 … Ctrl+9.
    ToWorkspace(u8),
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
                monitor: mon.map_or(w.monitor.clone(), |m| m.name.clone()),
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

/// Focus window `handle`, then the follow-up. Blocking; run it on a
/// thread once the panel has hidden. Returns the log line.
pub fn act(bin: &Path, handle: u64, then: TatamiThen) -> String {
    let id = handle.to_string();
    let msg = match run(bin, &["focus", "--window-id", &id], ACT_TIMEOUT) {
        Err(e) => format!("tatami: focus {handle} failed: {e}"),
        Ok(_) => {
            let ws;
            let follow: Option<Vec<&str>> = match then {
                TatamiThen::Focus => None,
                TatamiThen::Close => Some(vec!["close"]),
                TatamiThen::ToWorkspace(n) => {
                    ws = n.to_string();
                    Some(vec!["move-node-to-workspace", &ws])
                }
            };
            match follow {
                None => format!("tatami: focus {handle}"),
                Some(args) => match run(bin, &args, ACT_TIMEOUT) {
                    Ok(_) => format!("tatami: focus {handle}, {}", args.join(" ")),
                    Err(e) => format!("tatami: focus {handle}, {} failed: {e}", args.join(" ")),
                },
            }
        }
    };
    say!("{msg}");
    msg
}

/// The windows from `list-windows` and `list-monitors`, sorted (`parse`).
/// Blocking (up to 70 ms; `LIST_TIMEOUT` each); run on a worker thread.
pub fn list(bin: &Path) -> Result<Vec<Win>, String> {
    let w = run(bin, &["list-windows", "--all", "--json"], LIST_TIMEOUT)?;
    let m = run(bin, &["list-monitors", "--json"], LIST_TIMEOUT).ok();
    parse(&w, m.as_deref())
}

/// What lists the windows: `list` on the CLI, or a test's fake.
pub type Lister = Arc<dyn Fn() -> Result<Vec<Win>, String> + Send + Sync>;

pub struct TatamiSource {
    bin: PathBuf,
    wins: Vec<Win>,
    /// Why the last listing failed (`tatami is not running`), for the footer.
    error: Option<String>,
    lister: Lister,
}

impl TatamiSource {
    pub fn new(bin: PathBuf) -> TatamiSource {
        let b = bin.clone();
        TatamiSource {
            bin,
            wins: Vec::new(),
            error: None,
            lister: Arc::new(move || list(&b)),
        }
    }

    /// The given windows, which every refresh lists again (no CLI).
    #[cfg(test)]
    pub fn with_windows(wins: Vec<Win>) -> TatamiSource {
        let again = wins.clone();
        TatamiSource {
            bin: PathBuf::from("/nonexistent/tatami"),
            wins,
            error: None,
            lister: Arc::new(move || Ok(again.clone())),
        }
    }

    /// A refresh's lister in place of the CLI (a test's fake).
    #[cfg(test)]
    pub fn set_lister(&mut self, lister: Lister) {
        self.lister = lister;
    }

    /// The command half of a refresh, for a worker thread.
    pub fn lister(&self) -> Lister {
        self.lister.clone()
    }

    pub fn bin(&self) -> &Path {
        &self.bin
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Take a refresh's result. On failure the list is emptied and the
    /// reason kept for the footer (logged once per change of reason).
    pub fn apply(&mut self, listed: Result<Vec<Win>, String>) {
        match listed {
            Ok(wins) => {
                self.wins = wins;
                self.error = None;
            }
            Err(e) => {
                if self.error.as_deref() != Some(e.as_str()) {
                    say!("tatami: {e}");
                }
                self.wins.clear();
                self.error = Some(e);
            }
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

    /// App, title, workspace or monitor name, case-insensitive substring.
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        self.wins
            .iter()
            .filter(|w| {
                [&w.app, &w.title, &w.workspace, &w.monitor]
                    .iter()
                    .any(|t| super::matches(t, &q))
            })
            .map(|w| Row::Line {
                source: SourceId::Tatami,
                text: w.app.clone(),
                hint: hint(w),
                id: w.handle,
            })
            .collect()
    }

    fn activate(&self, row: &Row) -> Action {
        match row {
            Row::Line {
                source: SourceId::Tatami,
                id,
                ..
            } => Action::Tatami {
                handle: *id,
                then: TatamiThen::Focus,
            },
            _ => Action::Nothing,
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
