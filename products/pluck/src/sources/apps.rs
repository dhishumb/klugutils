//! Apps (3.38.0, Linux; plan `docs/plans/linux-wave-1.md`, Design 6): the
//! desktop entries in the XDG data dirs, as the launcher's apps. Enter
//! starts one, detached (its own process group, stdio closed), and the
//! panel hides.
//!
//! First two rows of their own: Terminal, which is Ply (`ply-main`, the
//! user's one-window script, when it is there, else `ply`), and Browser,
//! which is Ermine (`ermine`), each when found. Then every entry of
//! `$XDG_DATA_HOME/applications` and each `$XDG_DATA_DIRS/applications`
//! (default `~/.local/share`, then `/usr/local/share:/usr/share`), by name;
//! an earlier dir's file wins over a later one with the same desktop-file
//! id (`sub/foo.desktop` is `sub-foo.desktop`). Left out: not
//! `Type=Application`, `NoDisplay` or `Hidden`, an `OnlyShowIn` (dwm is no
//! desktop), a `TryExec` that is not on `PATH`, and no `Exec`. `Exec`'s
//! field codes (`%f %u %F %U …`) are dropped; `%%` is a `%`. An entry with
//! `Terminal=true` runs in Ply (`terminal::open`).
//!
//! Listed once per panel open (`on_open`), on the UI thread: a few hundred
//! small files, a few milliseconds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{Action, Source, SourceId};
use crate::app::Row;
use crate::command;

/// An app the launcher can start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// `Comment`, else `GenericName`: drawn dim after the name.
    pub hint: String,
    /// What to run.
    pub argv: Vec<String>,
    /// `Terminal=true`: run it in Ply.
    pub terminal: bool,
}

/// One desktop entry's `[Desktop Entry]` group as an `App`, or None when it
/// is not one to list (see the module docs). `on_path` says whether a
/// `TryExec` program is there. Pure (tested).
pub fn parse_desktop(text: &str, on_path: impl Fn(&str) -> bool) -> Option<App> {
    let mut in_group = false;
    let mut keys: BTreeMap<&str, &str> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_group = line == "[Desktop Entry]";
            continue;
        }
        if !in_group {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            // The first wins; localized keys (`Name[de]`) are other keys.
            keys.entry(k.trim()).or_insert(v.trim());
        }
    }
    let yes = |k: &str| keys.get(k).is_some_and(|v| v.eq_ignore_ascii_case("true"));
    if keys.get("Type") != Some(&"Application") || yes("NoDisplay") || yes("Hidden") {
        return None;
    }
    if keys.contains_key("OnlyShowIn") {
        return None;
    }
    if let Some(t) = keys.get("TryExec")
        && !t.is_empty()
        && !on_path(t)
    {
        return None;
    }
    let name = unescape(keys.get("Name")?);
    let argv = exec_argv(keys.get("Exec")?)?;
    if name.is_empty() || argv.is_empty() {
        return None;
    }
    let hint = keys
        .get("Comment")
        .or_else(|| keys.get("GenericName"))
        .map(|h| unescape(h))
        .unwrap_or_default();
    Some(App {
        name,
        hint,
        argv,
        terminal: yes("Terminal"),
    })
}

/// A string value's escapes: `\s \n \t \r \\`.
fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// `Exec` as an argv: words split on spaces, a `"…"` word with `\"`, `\``,
/// `\$` and `\\` escapes kept whole; field codes dropped, `%%` a `%`. None
/// for an unclosed quote. Pure (tested).
pub fn exec_argv(exec: &str) -> Option<Vec<String>> {
    // The string's own escapes first (`\\` in the file is one `\`).
    let exec = unescape_exec_string(exec);
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut it = exec.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' => {
                if has {
                    words.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            '"' => {
                has = true;
                loop {
                    match it.next()? {
                        '"' => break,
                        '\\' => match it.next()? {
                            e @ ('"' | '`' | '$' | '\\') => cur.push(e),
                            o => {
                                cur.push('\\');
                                cur.push(o);
                            }
                        },
                        o => cur.push(o),
                    }
                }
            }
            // A field code is nothing (an argument Pluck never passes).
            '%' => {
                if let Some('%') = it.next() {
                    cur.push('%');
                    has = true;
                }
            }
            o => {
                cur.push(o);
                has = true;
            }
        }
    }
    if has {
        words.push(cur);
    }
    Some(words)
}

/// `Exec`'s string-level escapes (`\\` → `\`), leaving quoting to
/// `exec_argv`.
fn unescape_exec_string(v: &str) -> String {
    v.replace("\\\\", "\\")
}

/// The dirs desktop entries are read from, in order (see the module docs).
pub fn app_dirs(
    data_home: Option<&std::ffi::OsStr>,
    data_dirs: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut v = Vec::new();
    match data_home.filter(|d| !d.is_empty()) {
        Some(d) => v.push(PathBuf::from(d)),
        None => {
            if let Some(h) = home {
                v.push(h.join(".local/share"));
            }
        }
    }
    match data_dirs.filter(|d| !d.is_empty()) {
        Some(d) => v.extend(std::env::split_paths(d)),
        None => v.extend(["/usr/local/share", "/usr/share"].map(PathBuf::from)),
    }
    v.into_iter().map(|d| d.join("applications")).collect()
}

/// Every app in `dirs`, by name (case-insensitive), the first dir's file
/// winning for each desktop-file id.
pub fn scan(dirs: &[PathBuf], on_path: impl Fn(&str) -> bool) -> Vec<App> {
    let mut by_id: BTreeMap<String, Option<App>> = BTreeMap::new();
    for dir in dirs {
        let mut files = Vec::new();
        collect(dir, dir, &mut files, 0);
        for (id, path) in files {
            if by_id.contains_key(&id) {
                continue;
            }
            let app = std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| parse_desktop(&t, &on_path));
            // A hidden entry in an earlier dir still hides a later one.
            by_id.insert(id, app);
        }
    }
    let mut apps: Vec<App> = by_id.into_values().flatten().collect();
    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.name.cmp(&b.name))
    });
    apps
}

/// `(desktop-file id, path)` of each `.desktop` under `dir`.
fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect(root, &p, out, depth + 1);
        } else if p.extension().is_some_and(|e| e == "desktop")
            && let Ok(rel) = p.strip_prefix(root)
        {
            let id = rel
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "-");
            out.push((id, p));
        }
    }
}

/// Whether `prog` (a name or a path) can be run: a path that is
/// executable, or a name found on `PATH` or in `~/.local/bin`.
pub fn on_path(prog: &str) -> bool {
    find_program(prog).is_some()
}

/// `prog` as a path to run: itself when it has a `/`, else the first
/// executable on `PATH`, then `~/.local/bin` (a daemon under systemd has
/// the manager's `PATH`, which lacks it).
pub fn find_program(prog: &str) -> Option<PathBuf> {
    if prog.contains('/') {
        let p = PathBuf::from(prog);
        return command::is_executable(&p).then_some(p);
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(h) = directories::BaseDirs::new() {
        dirs.push(h.home_dir().join(".local/bin"));
    }
    dirs.into_iter()
        .map(|d| d.join(prog))
        .find(|p| command::is_executable(p))
}

/// The rows' ids: the two fixed rows, then `FIRST_APP + index`.
const TERMINAL_ID: u64 = 1;
const BROWSER_ID: u64 = 2;
const FIRST_APP: u64 = 100;

/// What starting a row runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    /// A program, detached.
    Run(Vec<String>),
    /// A program in a Ply window (`Terminal=true`), titled after the app.
    InTerminal { title: String, argv: Vec<String> },
}

pub struct AppsSource {
    apps: Vec<App>,
    /// `ply-main`, else `ply` (None: no Terminal row).
    terminal: Option<PathBuf>,
    /// `ermine` (None: no Browser row).
    browser: Option<PathBuf>,
    dirs: Vec<PathBuf>,
}

/// Whether to have an Apps source: Linux, where the launcher is the
/// user's app menu (macOS has Spotlight and the Dock).
pub fn detect() -> bool {
    cfg!(target_os = "linux")
}

impl AppsSource {
    pub fn new() -> AppsSource {
        let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        let dirs = app_dirs(
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            std::env::var_os("XDG_DATA_DIRS").as_deref(),
            home.as_deref(),
        );
        AppsSource {
            apps: Vec::new(),
            terminal: None,
            browser: None,
            dirs,
        }
    }

    /// A source over `apps` with these fixed rows (tests).
    #[cfg(test)]
    pub fn with(apps: Vec<App>, terminal: Option<PathBuf>, browser: Option<PathBuf>) -> Self {
        AppsSource {
            apps,
            terminal,
            browser,
            dirs: Vec::new(),
        }
    }

    /// Read the dirs again (each time the panel opens Apps).
    pub fn reload(&mut self) {
        self.apps = scan(&self.dirs, on_path);
        self.terminal = find_program("ply-main").or_else(|| find_program("ply"));
        self.browser = find_program("ermine");
        say!(
            "apps: {} desktop entries; terminal {}; browser {}",
            self.apps.len(),
            self.terminal
                .as_deref()
                .map_or("none".into(), |p| p.display().to_string()),
            self.browser
                .as_deref()
                .map_or("none".into(), |p| p.display().to_string()),
        );
    }

    /// What starting row `id` runs.
    pub fn launch_of(&self, id: u64) -> Option<Launch> {
        let path = |p: &Path| vec![p.to_string_lossy().into_owned()];
        match id {
            TERMINAL_ID => self.terminal.as_deref().map(|p| Launch::Run(path(p))),
            BROWSER_ID => self.browser.as_deref().map(|p| Launch::Run(path(p))),
            n => {
                let app = self.apps.get(n.checked_sub(FIRST_APP)? as usize)?;
                Some(if app.terminal {
                    Launch::InTerminal {
                        title: app.name.clone(),
                        argv: app.argv.clone(),
                    }
                } else {
                    Launch::Run(app.argv.clone())
                })
            }
        }
    }
}

impl Source for AppsSource {
    fn id(&self) -> SourceId {
        SourceId::Apps
    }

    fn name(&self) -> &str {
        "Apps"
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Name, hint or program, case-insensitive substring.
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        let line = |text: &str, hint: String, id: u64| Row::Line {
            source: SourceId::Apps,
            text: text.to_string(),
            hint,
            id,
        };
        let mut v = Vec::new();
        if let Some(t) = &self.terminal {
            let hint = format!("Ply ({})", t.display());
            if super::matches("terminal", &q) || super::matches(&hint, &q) {
                v.push(line("Terminal", hint, TERMINAL_ID));
            }
        }
        if let Some(b) = &self.browser {
            let hint = format!("Ermine ({})", b.display());
            if super::matches("browser", &q) || super::matches(&hint, &q) {
                v.push(line("Browser", hint, BROWSER_ID));
            }
        }
        for (i, a) in self.apps.iter().enumerate() {
            let prog = a.argv.first().map_or("", |p| {
                Path::new(p)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(p)
            });
            if super::matches(&a.name, &q)
                || super::matches(&a.hint, &q)
                || super::matches(prog, &q)
            {
                v.push(line(&a.name, a.hint.clone(), FIRST_APP + i as u64));
            }
        }
        v
    }

    fn activate(&self, row: &Row) -> Action {
        match row {
            Row::Line {
                source: SourceId::Apps,
                id,
                ..
            } => Action::App(*id),
            _ => Action::Nothing,
        }
    }

    fn hint(&self) -> String {
        "Search apps · Enter starts one".into()
    }
}

/// [`spawn_in`] for a program that opens a window: a fullscreen window the person was in
/// leaves fullscreen first (`crate::fullscreen`), so the new one is not hidden under it.
pub fn spawn_window(argv: &[String]) -> Result<(), String> {
    spawn_window_in(argv, None, None)
}

/// [`spawn_window`] in `dir` (None: home), the program found on `path`
/// first and given it as its PATH (3.47.0: an editor Issei names, which
/// launchd's PATH may not have).
pub fn spawn_window_in(
    argv: &[String],
    dir: Option<&Path>,
    path: Option<&str>,
) -> Result<(), String> {
    crate::fullscreen::before_launch(&argv.join(" "));
    spawn_in(argv, dir, path)
}

/// `prog` on the directories of `path` (a PATH), else [`find_program`].
fn find_program_on(prog: &str, path: Option<&str>) -> Option<PathBuf> {
    if !prog.contains('/')
        && let Some(p) = path
        && let Some(found) = std::env::split_paths(p)
            .map(|d| d.join(prog))
            .find(|p| command::is_executable(p))
    {
        return Some(found);
    }
    find_program(prog)
}

/// Start `argv` detached: its own process group, stdio on /dev/null,
/// without the daemon's supervisor variables (so a restart of Pluck's
/// unit leaves it running), in `dir` (None: home), found on and given
/// `path` when one is given. Reaped on a thread.
fn spawn_in(argv: &[String], dir: Option<&Path>, path: Option<&str>) -> Result<(), String> {
    let (prog, args) = argv.split_first().ok_or("nothing to run")?;
    let bin = find_program_on(prog, path).ok_or_else(|| format!("{prog}: not found"))?;
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .env_remove("PLUCK_UNIT")
        .env_remove("INVOCATION_ID")
        .env_remove("JOURNAL_STREAM");
    if let Some(p) = path {
        cmd.env("PATH", p);
    }
    match dir {
        Some(d) => {
            cmd.current_dir(d);
        }
        None => {
            if let Some(h) = directories::BaseDirs::new() {
                cmd.current_dir(h.home_dir());
            }
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", bin.display()))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIREFOX: &str = "[Desktop Entry]
Version=1.0
Name=Firefox
Name[de]=Feuerfuchs
GenericName=Web Browser
Comment=Browse the World Wide Web
Exec=/usr/lib/firefox/firefox %u
Icon=firefox
Terminal=false
Type=Application

[Desktop Action new-window]
Name=New Window
Exec=/usr/lib/firefox/firefox --new-window %u
";

    fn yes(_: &str) -> bool {
        true
    }

    #[test]
    fn a_desktop_entry_is_an_app_with_its_field_codes_dropped() {
        let a = parse_desktop(FIREFOX, yes).unwrap();
        assert_eq!(a.name, "Firefox", "the unlocalized name");
        assert_eq!(a.hint, "Browse the World Wide Web");
        assert_eq!(a.argv, ["/usr/lib/firefox/firefox"]);
        assert!(!a.terminal);
        let htop = "[Desktop Entry]\nType=Application\nName=htop\nGenericName=Process Viewer\nExec=htop\nTerminal=true\n";
        let h = parse_desktop(htop, yes).unwrap();
        assert_eq!(h.hint, "Process Viewer");
        assert!(h.terminal);
    }

    #[test]
    fn hidden_other_desktops_and_missing_programs_are_left_out() {
        let base = "[Desktop Entry]\nType=Application\nName=X\nExec=x\n";
        assert!(parse_desktop(base, yes).is_some());
        for extra in [
            "NoDisplay=true\n",
            "Hidden=true\n",
            "OnlyShowIn=KDE;\n",
            "TryExec=x-missing\n",
        ] {
            let t = format!("{base}{extra}");
            assert!(parse_desktop(&t, |p| p != "x-missing").is_none(), "{extra}");
        }
        assert!(parse_desktop("[Desktop Entry]\nType=Link\nName=L\nURL=x\n", yes).is_none());
        assert!(parse_desktop("[Desktop Entry]\nType=Application\nName=N\n", yes).is_none());
        assert!(parse_desktop("[Other]\nType=Application\nName=N\nExec=n\n", yes).is_none());
    }

    #[test]
    fn exec_quoting_and_field_codes() {
        let w = |s: &str| exec_argv(s).unwrap();
        assert_eq!(w("gimp-2.10 %U"), ["gimp-2.10"]);
        assert_eq!(
            w(r#""/opt/My App/run" --flag "a \"b\"" %f"#),
            ["/opt/My App/run", "--flag", r#"a "b""#]
        );
        assert_eq!(w("printf 100%% %c"), ["printf", "100%"]);
        assert_eq!(w(r#"sh -c "echo \\$HOME""#), ["sh", "-c", "echo $HOME"]);
        assert_eq!(w(r#"x """#), ["x", ""]);
        assert_eq!(exec_argv(r#"x "unclosed"#), None);
    }

    #[test]
    fn the_dirs_follow_xdg_and_an_earlier_file_wins() {
        let home = Path::new("/home/u");
        assert_eq!(
            app_dirs(None, None, Some(home)),
            [
                "/home/u/.local/share/applications",
                "/usr/local/share/applications",
                "/usr/share/applications"
            ]
            .map(PathBuf::from)
        );
        assert_eq!(
            app_dirs(
                Some(std::ffi::OsStr::new("/d/h")),
                Some(std::ffi::OsStr::new("/a:/b")),
                Some(home)
            ),
            ["/d/h/applications", "/a/applications", "/b/applications"].map(PathBuf::from)
        );

        let t = std::env::temp_dir().join(format!("pluck-apps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let (a, b) = (t.join("a"), t.join("b"));
        std::fs::create_dir_all(a.join("sub")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let entry = |name: &str, exec: &str| {
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n")
        };
        std::fs::write(a.join("editor.desktop"), entry("Editor (mine)", "myedit")).unwrap();
        std::fs::write(b.join("editor.desktop"), entry("Editor", "edit")).unwrap();
        std::fs::write(b.join("zeal.desktop"), entry("zeal", "zeal")).unwrap();
        std::fs::write(a.join("sub/tool.desktop"), entry("Tool", "tool")).unwrap();
        // Hidden in `a`: also gone from `b`.
        std::fs::write(
            a.join("gone.desktop"),
            "[Desktop Entry]\nType=Application\nName=Gone\nExec=g\nHidden=true\n",
        )
        .unwrap();
        std::fs::write(b.join("gone.desktop"), entry("Gone", "g")).unwrap();
        let apps = scan(&[a, b], yes);
        let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Editor (mine)", "Tool", "zeal"]);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn rows_put_terminal_and_browser_first_and_search_names_hints_and_programs() {
        let apps = vec![
            App {
                name: "GIMP".into(),
                hint: "Image editor".into(),
                argv: vec!["gimp".into()],
                terminal: false,
            },
            App {
                name: "htop".into(),
                hint: "Process viewer".into(),
                argv: vec!["/usr/bin/htop".into()],
                terminal: true,
            },
        ];
        let s = AppsSource::with(
            apps,
            Some(PathBuf::from("/home/u/.local/bin/ply-main")),
            Some(PathBuf::from("/home/u/.local/bin/ermine")),
        );
        let texts = |q: &str| -> Vec<String> {
            s.rows(0, q)
                .iter()
                .map(|r| match r {
                    Row::Line { text, .. } => text.clone(),
                    _ => String::new(),
                })
                .collect()
        };
        assert_eq!(texts(""), ["Terminal", "Browser", "GIMP", "htop"]);
        assert_eq!(texts("ply"), ["Terminal"]);
        assert_eq!(texts("ermine"), ["Browser"]);
        assert_eq!(texts("image"), ["GIMP"]);
        assert_eq!(texts("HTOP"), ["htop"]);
        let rows = s.rows(0, "");
        assert_eq!(s.activate(&rows[0]), Action::App(TERMINAL_ID));
        assert_eq!(
            s.launch_of(TERMINAL_ID),
            Some(Launch::Run(vec!["/home/u/.local/bin/ply-main".into()]))
        );
        assert_eq!(
            s.launch_of(BROWSER_ID),
            Some(Launch::Run(vec!["/home/u/.local/bin/ermine".into()]))
        );
        assert_eq!(
            s.launch_of(FIRST_APP),
            Some(Launch::Run(vec!["gimp".into()]))
        );
        assert_eq!(
            s.launch_of(FIRST_APP + 1),
            Some(Launch::InTerminal {
                title: "htop".into(),
                argv: vec!["/usr/bin/htop".into()]
            })
        );
        assert_eq!(s.launch_of(FIRST_APP + 2), None);
        let bare = AppsSource::with(Vec::new(), None, None);
        assert!(bare.rows(0, "").is_empty());
    }
}
