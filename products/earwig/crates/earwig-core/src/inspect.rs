//! Gathering a [`ProcessOverview`] from a live process (see
//! [`crate::overview`] for what each part means). [`process_overview`]
//! does it once (`earwig info`); a session keeps an [`Inspector`] and
//! refreshes it (resources every second, the rest every few seconds, the
//! code section once and when the working directory changes).

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::listeners::{AppInfo, app_info_of, home_dir, markers_at};
use crate::model::{ConnState, Connection, Direction, Protocol, now_ms};
use crate::overview::{
    CodeSection, EnvSection, ListenPort, NetworkSummary, ProcessOverview, ProcessSection,
    ProjectInfo, RemoteCount, ResourceSample, RuntimeInfo, RuntimeKind, deps_text_for, elf_section,
    entry_script, frameworks, git_dirty, git_info, go_version, has_rust_markers, macho_section,
    own_source_files, python_venv, symbols_info,
};
use crate::platform;

/// Resource samples kept for the charts (two minutes at one a second).
pub const HISTORY: usize = 120;
/// How often `git status` runs for the dirty flag.
const GIT_EVERY: Duration = Duration::from_secs(15);

/// Keeps what is slow to learn (the code section) and what needs two
/// readings (CPU use).
pub struct Inspector {
    pid: u32,
    last_cpu: Option<(Instant, u64)>,
    code: Option<(Option<String>, CodeSection)>,
    git_checked: Option<Instant>,
    history: VecDeque<ResourceSample>,
}

fn read_head(path: &Path, max: usize) -> Vec<u8> {
    use std::io::Read;
    let mut buf = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(max as u64).read_to_end(&mut buf);
    }
    buf
}

/// The runtime of a compiled program and, for Go, its version, from its
/// executable: Go binaries have a `__go_buildinfo` section; Rust ones
/// carry [`has_rust_markers`] in their constant strings (the `__const`
/// and `__cstring` sections, up to 64 MB each, so even large binaries
/// are cheap to look at); on Linux the ELF `.go.buildinfo` and `.rodata`
/// sections. Used by the listener list and the Overview
/// alike (see [`crate::AppInfo::classify_with`]).
pub(crate) fn probe_binary(path: &Path) -> (RuntimeKind, Option<String>) {
    use std::io::{Read, Seek, SeekFrom};
    const MAX_SECTION: u64 = 64 * 1024 * 1024;
    let head = read_head(path, 256 * 1024);
    let Ok(mut f) = std::fs::File::open(path) else {
        return (RuntimeKind::Native, None);
    };
    let mut read_at = |off: u64, size: u64| -> Vec<u8> {
        let mut buf = Vec::new();
        if f.seek(SeekFrom::Start(off)).is_ok() {
            let _ = (&mut f).take(size.min(MAX_SECTION)).read_to_end(&mut buf);
        }
        buf
    };
    if let Some((off, size)) = macho_section(&head, "__go_buildinfo") {
        let info = read_at(off, size.min(64 * 1024));
        return (RuntimeKind::Go, go_version(&info));
    }
    if has_rust_markers(&head) {
        return (RuntimeKind::Rust, None);
    }
    for name in ["__const", "__cstring"] {
        if let Some((off, size)) = macho_section(&head, name)
            && has_rust_markers(&read_at(off, size))
        {
            return (RuntimeKind::Rust, None);
        }
    }
    // ELF (Linux): the same questions of `.go.buildinfo` and `.rodata`.
    if head.starts_with(b"\x7fELF") {
        if let Some((off, size)) = elf_section(&mut read_at, ".go.buildinfo") {
            let info = read_at(off, size.min(64 * 1024));
            return (RuntimeKind::Go, go_version(&info));
        }
        if let Some((off, size)) = elf_section(&mut read_at, ".rodata")
            && has_rust_markers(&read_at(off, size))
        {
            return (RuntimeKind::Rust, None);
        }
    }
    (RuntimeKind::Native, None)
}

/// `<exe> --version`, first line, with a timeout. Only for interpreters
/// whose version flag is quick and side-effect free.
fn version_of(exe: &str) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > Duration::from_secs(2) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return None,
        }
    }
    let out = child.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(if out.stdout.is_empty() {
        &out.stderr
    } else {
        &out.stdout
    })
    .into_owned();
    let line = text.lines().next()?.trim();
    // "Python 3.12.4", "v22.3.0", "ruby 3.3.0 (...)".
    let v = line
        .split_whitespace()
        .find(|w| {
            w.trim_start_matches('v')
                .starts_with(|c: char| c.is_ascii_digit())
        })
        .unwrap_or(line);
    (!v.is_empty()).then(|| v.to_string())
}

/// The code section: runtime, frameworks, project, entry, symbols. The
/// runtime and the project come from `app` ([`crate::AppInfo`], the
/// listener list's detection), so the two never disagree.
fn code_section(
    app: &AppInfo,
    exe: Option<&str>,
    argv: &[String],
    cwd: Option<&str>,
    env: &[(String, String)],
) -> CodeSection {
    let mut code = CodeSection::default();
    let home = home_dir().map(PathBuf::from);
    let cwd_path = cwd.map(PathBuf::from);
    // The executable may be unreadable (another user's process, or a
    // program updated while it runs): the runtime and project are still
    // the listener list's; only the version and symbols need the file.
    let kind = app.runtime;
    let mut runtime = RuntimeInfo {
        kind,
        ..RuntimeInfo::default()
    };
    if kind.is_interpreted() {
        runtime.interpreter = exe.map(str::to_string);
    }
    match (kind, exe) {
        (_, None) => {}
        (RuntimeKind::Python, Some(exe)) => {
            let interp = argv
                .first()
                .filter(|a| a.contains('/'))
                .map(|a| match &cwd_path {
                    Some(c) if Path::new(a).is_relative() => {
                        c.join(a).to_string_lossy().into_owned()
                    }
                    _ => a.clone(),
                })
                .unwrap_or_else(|| exe.to_string());
            let (venv, cfg_version) = python_venv(&interp, env);
            runtime.venv = venv;
            runtime.version = cfg_version
                .map(|v| v.trim_end_matches(".final.0").to_string())
                .or_else(|| version_of(exe));
        }
        (
            RuntimeKind::Node | RuntimeKind::Ruby | RuntimeKind::Deno | RuntimeKind::Bun,
            Some(exe),
        ) => {
            runtime.version = version_of(exe);
        }
        (RuntimeKind::Go, Some(exe)) => runtime.version = probe_binary(Path::new(exe)).1,
        _ => {}
    }
    code.entry = entry_script(kind, argv, cwd_path.as_deref());
    // The project: the script's, the virtualenv's or the build's, else
    // the working directory's (see `AppInfo::classify`).
    let mut deps = String::new();
    match app.project_root.as_deref().map(PathBuf::from) {
        Some(root) => {
            let markers = markers_at(&root, &|p: &Path| p.exists());
            deps = deps_text_for(&root, exe.map(Path::new));
            let mut git = git_info(&root, home.as_deref());
            if let Some(g) = &mut git
                && let Some(r) = &g.root
            {
                match git_dirty(Path::new(r), Duration::from_secs(3)) {
                    Ok(d) => g.dirty = Some(d),
                    Err(e) => g.note = Some(e),
                }
            }
            // The same rule as the listener list's (`AppInfo::package`).
            let package = crate::overview::manifest_name_for(&root, exe.map(Path::new))
                .filter(|p| Some(p) != app.project.as_ref());
            code.project = Some(ProjectInfo {
                root: root.to_string_lossy().into_owned(),
                name: app.project.clone(),
                package,
                markers,
                git,
            });
        }
        None => {
            code.project_note = Some(match &cwd_path {
                Some(c) => format!(
                    "no project files (.git, pyproject.toml, package.json, Cargo.toml, go.mod, ...) in {} or above it, in your home folder or a scratch folder",
                    c.display()
                ),
                None => {
                    "the working directory is not readable, so no project was looked for".into()
                }
            });
        }
    }
    let entry_text = code
        .entry
        .as_deref()
        .filter(|e| e.starts_with('/'))
        .and_then(|e| {
            let b = read_head(Path::new(e), 256 * 1024);
            (!b.is_empty()).then(|| String::from_utf8_lossy(&b).into_owned())
        });
    code.frameworks = frameworks(argv, entry_text.as_deref(), &deps);
    if let Some(exe) = exe
        && !kind.is_interpreted()
        && kind != RuntimeKind::Unknown
    {
        let head = read_head(Path::new(exe), 256 * 1024);
        code.symbols = Some(symbols_info(Path::new(exe), &head));
    }
    code.runtime = (kind != RuntimeKind::Unknown).then_some(runtime);
    code
}

fn network_from_connections(conns: &[Connection]) -> (u32, u32, Vec<RemoteCount>) {
    let mut inbound = 0;
    let mut outbound = 0;
    let mut remotes: BTreeMap<String, RemoteCount> = BTreeMap::new();
    for c in conns {
        if matches!(c.state, ConnState::Closed | ConnState::Listen) {
            continue;
        }
        match c.direction {
            Direction::Inbound => inbound += 1,
            Direction::Outbound => {
                outbound += 1;
                let name = format!("{}:{}", c.host_or_ip(), c.remote.port());
                let e = remotes.entry(name.clone()).or_insert_with(|| RemoteCount {
                    name,
                    service: c.service.as_ref().map(|s| s.label()),
                    connections: 0,
                });
                e.connections += 1;
            }
        }
    }
    let mut top: Vec<RemoteCount> = remotes.into_values().collect();
    top.sort_by(|a, b| b.connections.cmp(&a.connections).then(a.name.cmp(&b.name)));
    top.truncate(8);
    (inbound, outbound, top)
}

/// Connections from one socket read, for when no session tracks them.
fn connections_now(pids: &[u32]) -> Vec<Connection> {
    let Ok(socks) = platform::pid_sockets(pids) else {
        return Vec::new();
    };
    let listen: Vec<u16> = socks
        .iter()
        .filter(|s| s.state == ConnState::Listen)
        .map(|s| s.local.port())
        .collect();
    socks
        .into_iter()
        .filter(|s| s.protocol == Protocol::Tcp && s.state != ConnState::Listen)
        .map(|s| {
            let direction = if listen.contains(&s.local.port()) {
                Direction::Inbound
            } else {
                Direction::Outbound
            };
            Connection {
                id: 0,
                pid: s.pid,
                process: String::new(),
                protocol: s.protocol,
                local: s.local,
                remote: s.remote,
                host: None,
                host_source: None,
                service: crate::services::classify(None, s.remote.port(), s.protocol),
                state: s.state,
                direction,
                bytes_in: None,
                bytes_out: None,
                first_seen_ms: 0,
                last_seen_ms: 0,
                closed_ms: None,
            }
        })
        .collect()
}

impl Inspector {
    pub fn new(pid: u32) -> Inspector {
        Inspector {
            pid,
            last_cpu: None,
            code: None,
            git_checked: None,
            history: VecDeque::new(),
        }
    }

    /// Resource figures now; CPU use is over the time since the previous
    /// call (none on the first). Kept in [`Inspector::history`].
    pub fn sample(&mut self) -> Option<ResourceSample> {
        let raw = platform::resources(self.pid)?;
        let now = Instant::now();
        let cpu_tenths = self.last_cpu.and_then(|(t, ns)| {
            let wall = now.duration_since(t).as_nanos() as u64;
            (wall > 0).then(|| (raw.cpu_ns.saturating_sub(ns) * 1000 / wall) as u32)
        });
        self.last_cpu = Some((now, raw.cpu_ns));
        let s = ResourceSample {
            ts_ms: now_ms(),
            pid: self.pid,
            cpu_tenths,
            cpu_time_ms: raw.cpu_ns / 1_000_000,
            resident_bytes: raw.resident_bytes,
            footprint_bytes: raw.footprint_bytes,
            threads: raw.threads,
            open_files: raw.open_files,
            sockets: raw.sockets,
        };
        if self.history.len() >= HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(s.clone());
        Some(s)
    }

    /// Samples so far, oldest first.
    pub fn history(&self) -> Vec<ResourceSample> {
        self.history.iter().cloned().collect()
    }

    /// Everything but resources. `conns`: the session's connections
    /// (with names), or `None` to read the sockets now.
    pub fn overview(
        &mut self,
        include_children: bool,
        conns: Option<&[Connection]>,
    ) -> Option<ProcessOverview> {
        let pid = self.pid;
        let st = platform::proc_status(pid)?;
        let args = platform::proc_args_full(pid);
        let info = platform::process_info(pid);
        let exe = info.as_ref().and_then(|p| p.path.clone());
        let cwd = platform::cwd(pid);
        let [stdin, stdout, stderr] = platform::std_streams(pid);
        let lineage = platform::lineage(pid);
        let children = platform::children(pid);
        let tty = [&stdin, &stdout, &stderr]
            .iter()
            .find(|s| s.kind == crate::overview::StreamKind::Terminal)
            .and_then(|s| s.path.clone());
        let (argv, argv_note, env) = match &args {
            Ok(a) => (a.argv.clone(), None, a.env.clone()),
            Err(e) => (Vec::new(), Some(e.clone()), Vec::new()),
        };
        let process = ProcessSection {
            pid,
            name: st.name.clone(),
            parent: lineage.first().cloned(),
            user: platform::user_name(st.uid),
            uid: Some(st.uid),
            executable: exe.clone(),
            argv: argv.clone(),
            argv_note,
            cwd: cwd.as_ref().ok().cloned(),
            cwd_note: cwd.as_ref().err().cloned(),
            started_ms: Some(st.started_ms),
            state: Some(st.state.clone()),
            stdin,
            stdout,
            stderr,
            tty,
            pgid: Some(st.pgid),
            children,
            lineage,
        };
        // Code: once, again when the working directory changes; the git
        // dirty flag every GIT_EVERY.
        let cwd_now = cwd.as_ref().ok().cloned();
        let stale = self.code.as_ref().is_none_or(|(c, _)| *c != cwd_now);
        if stale {
            // The same facts the listener list classifies from.
            let app = match &info {
                Some(p) => app_info_of(
                    pid,
                    &p.name,
                    &p.command,
                    p.path.as_deref(),
                    home_dir().as_deref(),
                ),
                None => AppInfo::default(),
            };
            let code = code_section(&app, exe.as_deref(), &argv, cwd_now.as_deref(), &env);
            self.code = Some((cwd_now.clone(), code));
            self.git_checked = Some(Instant::now());
        } else if self.git_checked.is_none_or(|t| t.elapsed() >= GIT_EVERY) {
            self.git_checked = Some(Instant::now());
            if let Some((_, code)) = &mut self.code
                && let Some(g) = code.project.as_mut().and_then(|p| p.git.as_mut())
                && let Some(r) = g.root.clone()
            {
                match git_dirty(Path::new(&r), Duration::from_secs(3)) {
                    Ok(d) => {
                        g.dirty = Some(d);
                        g.note = None;
                    }
                    Err(e) => g.note = Some(e),
                }
            }
        }
        let mut code = self
            .code
            .as_ref()
            .map(|(_, c)| c.clone())
            .unwrap_or_default();
        // Source files: what the process (and children) hold open under
        // the project root.
        let mut pids = vec![pid];
        if include_children {
            pids.extend(platform::descendants(pid));
        }
        match (&code.project, platform::open_files(&pids)) {
            (Some(p), Ok(files)) => {
                let open: Vec<String> = files.into_iter().map(|f| f.path).collect();
                code.source_files = own_source_files(Path::new(&p.root), &open);
                if let Some(e) = code.entry.as_deref().filter(|e| e.starts_with('/'))
                    && !code.source_files.iter().any(|f| f == e)
                    && Path::new(e).is_file()
                {
                    code.source_files.insert(0, e.to_string());
                }
                let rt = code.runtime.as_ref().map(|r| r.kind);
                code.source_note = match rt {
                    Some(RuntimeKind::Python | RuntimeKind::Node | RuntimeKind::Ruby) => Some(
                        "interpreters close source files after loading them: only the entry script and files held open are listed (earwig does not inject into the process)".into(),
                    ),
                    _ if code.source_files.is_empty() => {
                        Some("no files under the project folder are open".into())
                    }
                    _ => None,
                };
            }
            (Some(_), Err(e)) => code.source_note = Some(format!("open files not readable: {e}")),
            (None, _) => code.source_note = Some("no project folder, so no source files".into()),
        }
        // Network.
        let mut network = NetworkSummary::default();
        match platform::listen_sockets() {
            Ok(socks) => {
                let mut l: Vec<ListenPort> = socks
                    .into_iter()
                    .filter(|s| pids.contains(&s.pid))
                    .map(|s| ListenPort {
                        port: s.port,
                        address: s.addr.to_string(),
                        pid: s.pid,
                    })
                    .collect();
                l.sort_by(|a, b| a.port.cmp(&b.port).then(a.address.cmp(&b.address)));
                l.dedup();
                network.listening = l;
            }
            Err(e) => network.note = Some(format!("listening sockets not readable: {e}")),
        }
        let owned;
        let conns = match conns {
            Some(c) => c,
            None => {
                owned = connections_now(&pids);
                &owned
            }
        };
        let (i, o, top) = network_from_connections(conns);
        network.inbound_open = i;
        network.outbound_open = o;
        network.top_remotes = top;
        let mut names: Vec<String> = env.iter().map(|(k, _)| k.clone()).collect();
        names.sort();
        names.dedup();
        let env = EnvSection {
            note: match &args {
                Err(e) => Some(format!("environment {e}")),
                Ok(_) => Some(
                    "names only; values can hold secrets (reveal them in the window, or `earwig info --env`). This is the environment the process started with.".into(),
                ),
            },
            names,
        };
        let resources = self.history.back().cloned();
        Some(ProcessOverview {
            ts_ms: now_ms(),
            resources_note: resources
                .is_none()
                .then(|| "resource figures not readable for this process".into()),
            resources,
            process,
            network,
            code,
            env,
        })
    }
}

/// One overview of a running process, now (`earwig info`). CPU use is
/// measured over `cpu_window`.
pub fn process_overview(pid: u32, cpu_window: Duration) -> Result<ProcessOverview> {
    if !platform::is_alive(pid) {
        return Err(Error::NoSuchProcess(pid));
    }
    let mut ins = Inspector::new(pid);
    ins.sample();
    std::thread::sleep(cpu_window);
    ins.sample();
    ins.overview(true, None).ok_or(Error::NoSuchProcess(pid))
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn overview_of_this_test_process() {
        let me = std::process::id();
        let o = process_overview(me, Duration::from_millis(50)).unwrap();
        assert_eq!(o.process.pid, me);
        assert!(!o.process.argv.is_empty());
        assert!(o.process.cwd.is_some(), "{:?}", o.process.cwd_note);
        assert!(o.resources.as_ref().is_some_and(|r| r.cpu_tenths.is_some()));
        // Names only, never values.
        assert!(o.env.names.iter().any(|n| n == "PATH" || n == "HOME"));
        let json = serde_json::to_string(&o).unwrap();
        let home = std::env::var("HOME").unwrap_or_default();
        assert!(!json.contains(&format!("\"HOME={home}")));
        // This crate is a Cargo project in a git repository.
        let p = o.code.project.as_ref().expect("project");
        assert!(p.markers.iter().any(|m| m == "Cargo.toml"), "{p:?}");
        assert!(
            matches!(
                o.code.runtime.as_ref().map(|r| r.kind),
                Some(RuntimeKind::Rust)
            ),
            "{:?} {:?}",
            o.code,
            o.process.executable
        );
        assert!(o.code.symbols.is_some());
    }

    /// The listener list and the Overview read a process the same way.
    #[test]
    fn overview_agrees_with_the_listener_list() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let listed = crate::list_listeners()
            .unwrap()
            .into_iter()
            .find(|x| x.port == port)
            .and_then(|x| x.app)
            .expect("own listener listed");
        let o = process_overview(std::process::id(), Duration::ZERO).unwrap();
        let p = o.code.project.as_ref().expect("project");
        assert_eq!(p.name, listed.project);
        assert_eq!(Some(p.root.as_str()), listed.project_root.as_deref());
        assert_eq!(
            o.code.runtime.as_ref().map(|r| r.kind),
            Some(listed.runtime)
        );
        assert_eq!(o.process.cwd, listed.cwd);
    }

    /// Real binaries: this Rust test binary, and Go and Rust programs
    /// when installed. Each probe must stay cheap.
    #[test]
    fn probes_real_binaries() {
        let me = std::env::current_exe().unwrap();
        let t = Instant::now();
        assert_eq!(probe_binary(&me).0, RuntimeKind::Rust);
        eprintln!("probe {}: {:?}", me.display(), t.elapsed());
        for (path, want) in [
            ("/opt/homebrew/bin/gh", RuntimeKind::Go),
            ("/opt/homebrew/bin/podman", RuntimeKind::Go),
            ("/bin/ls", RuntimeKind::Native),
        ] {
            let p = Path::new(path);
            if !p.exists() {
                continue;
            }
            let t = Instant::now();
            let (kind, version) = probe_binary(p);
            eprintln!("probe {path}: {kind:?} {version:?} in {:?}", t.elapsed());
            assert_eq!(kind, want, "{path}");
            if want == RuntimeKind::Go {
                assert!(version.is_some_and(|v| v.starts_with("go1.")));
            }
        }
    }

    #[test]
    fn missing_pid_is_an_error() {
        assert!(matches!(
            process_overview(999_999, Duration::ZERO),
            Err(Error::NoSuchProcess(999_999))
        ));
    }

    #[test]
    fn connection_counts_and_top_remotes() {
        let mk = |remote: &str, dir: Direction, state: ConnState, host: Option<&str>| Connection {
            id: 0,
            pid: 1,
            process: String::new(),
            protocol: Protocol::Tcp,
            local: "127.0.0.1:8000".parse().unwrap(),
            remote: remote.parse().unwrap(),
            host: host.map(str::to_string),
            host_source: None,
            service: None,
            state,
            direction: dir,
            bytes_in: None,
            bytes_out: None,
            first_seen_ms: 0,
            last_seen_ms: 0,
            closed_ms: None,
        };
        let conns = vec![
            mk(
                "10.0.0.1:5432",
                Direction::Outbound,
                ConnState::Established,
                Some("db"),
            ),
            mk(
                "10.0.0.1:5432",
                Direction::Outbound,
                ConnState::Established,
                Some("db"),
            ),
            mk(
                "1.2.3.4:443",
                Direction::Outbound,
                ConnState::Established,
                None,
            ),
            mk(
                "127.0.0.1:5000",
                Direction::Inbound,
                ConnState::Established,
                None,
            ),
            mk("1.2.3.5:443", Direction::Outbound, ConnState::Closed, None),
        ];
        let (i, o, top) = network_from_connections(&conns);
        assert_eq!((i, o), (1, 3));
        assert_eq!(top[0].name, "db:5432");
        assert_eq!(top[0].connections, 2);
    }
}
