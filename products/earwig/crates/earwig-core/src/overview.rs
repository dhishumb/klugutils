//! What a process is: its executable, arguments, working directory, where
//! its output goes, its resources, its listening ports, its runtime and
//! its project ([`ProcessOverview`], the Overview tab and `earwig info`).
//!
//! Everything is read without privileges and without touching the
//! process: libproc and `sysctl(KERN_PROCARGS2)` for the process, the file
//! system for the project (`.git` is read directly; `git status` runs
//! read-only with optional locks off and a timeout), the executable's own
//! header for symbols. Nothing is injected into interpreters, so for
//! Python or Node only the files the process holds open are listed as
//! its source files.
//!
//! Each section that cannot be determined carries a `note` saying why,
//! rather than being left blank. Environment **values** are never part of
//! an overview, an event or an export: only the variable names.
//! [`crate::Session::environment`] reads values on request, redacting
//! secret-looking ones (see [`redact_env`]) unless the session reveals
//! secrets.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::Millis;

/// Everything earwig knows about a watched process. Sent as
/// [`crate::Event::Overview`]; see the module docs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ProcessOverview {
    /// When these facts were read.
    pub ts_ms: Millis,
    pub process: ProcessSection,
    /// The latest resource figures.
    pub resources: Option<ResourceSample>,
    /// Why `resources` is missing, when it is.
    pub resources_note: Option<String>,
    pub network: NetworkSummary,
    pub code: CodeSection,
    pub env: EnvSection,
}

impl ProcessOverview {
    /// The earwig that started this process with its helpers inside (it
    /// runs under `earwig run`, the window's run box or a restart):
    /// earwig's in-process helpers are named in its environment
    /// (`EARWIG_IP_SOCK`, `EARWIG_AGENT_SOCK`). Its label (`earwig
    /// (63651)`, the reader of its output or an ancestor), or `an earwig`
    /// when which one is not found. Decided from these facts only, so
    /// "earwig did not start it" is never said of a process an earwig
    /// started, and "started it with earwig's helpers" never of one that
    /// merely descends from an earwig (`earwig drive`'s outside program,
    /// a terminal opened from one).
    pub fn started_by_earwig(&self) -> Option<String> {
        let helpers = [crate::inproc::ENV_SOCKET, crate::inproc::ENV_AGENT];
        if !self.env.names.iter().any(|n| helpers.contains(&n.as_str())) {
            return None;
        }
        let is_earwig = |b: &ProcBrief| {
            let exe = b.executable.as_deref().unwrap_or("");
            b.name == "earwig" || exe.rsplit('/').next() == Some("earwig")
        };
        let found = self
            .process
            .stdout
            .peer
            .iter()
            .chain(self.process.stderr.peer.iter())
            .chain(self.process.lineage.iter())
            .find(|b| is_earwig(b));
        Some(found.map_or_else(|| "an earwig".to_string(), ProcBrief::label))
    }
}

/// The process itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ProcessSection {
    pub pid: u32,
    pub name: String,
    pub parent: Option<ProcBrief>,
    /// Login name of the owner.
    pub user: Option<String>,
    pub uid: Option<u32>,
    /// Path of the executable.
    pub executable: Option<String>,
    /// Every argument, `argv[0]` first.
    pub argv: Vec<String>,
    /// Why `argv` is empty, when it is.
    pub argv_note: Option<String>,
    pub cwd: Option<String>,
    pub cwd_note: Option<String>,
    pub started_ms: Option<Millis>,
    /// `running`, `sleeping`, `stopped`, `zombie`.
    pub state: Option<String>,
    pub stdin: StdStream,
    pub stdout: StdStream,
    pub stderr: StdStream,
    /// The controlling terminal (`/dev/ttys012`), when it has one.
    pub tty: Option<String>,
    /// Process group (a shell job).
    pub pgid: Option<u32>,
    pub children: Vec<ProcBrief>,
    /// Ancestors, parent first, up to (not including) launchd.
    pub lineage: Vec<ProcBrief>,
}

/// A process in a list (children, ancestors).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ProcBrief {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    /// Arguments joined by spaces (empty when not readable).
    pub command: String,
    pub executable: Option<String>,
    pub uid: Option<u32>,
    pub pgid: Option<u32>,
    /// Controlling terminal device number (0: none).
    pub tty_dev: Option<u32>,
    pub started_ms: Option<Millis>,
}

impl ProcBrief {
    /// `uv (4242)`.
    pub fn label(&self) -> String {
        format!("{} ({})", self.name, self.pid)
    }
}

/// Where one of stdin/stdout/stderr goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StreamKind {
    /// A terminal (`/dev/ttys012`): no other program can read it.
    Terminal,
    /// A regular file (earwig follows it).
    File,
    /// A pipe, usually to another process (`| tee`, a supervisor).
    Pipe,
    /// A socket (some supervisors).
    Socket,
    /// `/dev/null`: the output is discarded.
    Null,
    /// Another device.
    Device,
    /// The descriptor is not open.
    Closed,
    /// Not known (not readable for this process, or not looked at).
    #[default]
    #[serde(other)]
    Unknown,
}

/// One standard stream.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct StdStream {
    pub kind: StreamKind,
    /// The terminal, file or device path.
    pub path: Option<String>,
    /// For a pipe: the process at the other end, when found.
    pub peer: Option<ProcBrief>,
    pub note: Option<String>,
}

impl StdStream {
    pub fn new(kind: StreamKind, path: Option<String>) -> StdStream {
        StdStream {
            kind,
            path,
            ..StdStream::default()
        }
    }

    /// `terminal /dev/ttys012`, `file /tmp/out.log`, `pipe to tee (4242)`.
    pub fn describe(&self) -> String {
        let path = self.path.as_deref().unwrap_or("?");
        match self.kind {
            StreamKind::Terminal => format!("terminal {path}"),
            StreamKind::File => format!("file {path}"),
            StreamKind::Pipe => match &self.peer {
                Some(p) => format!("pipe to {}", p.label()),
                None => "pipe".into(),
            },
            StreamKind::Socket => "socket".into(),
            StreamKind::Null => "/dev/null (discarded)".into(),
            StreamKind::Device => format!("device {path}"),
            StreamKind::Closed => "closed".into(),
            StreamKind::Unknown => match &self.note {
                Some(n) => format!("unknown ({n})"),
                None => "unknown".into(),
            },
        }
    }
}

/// CPU, memory and descriptors at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ResourceSample {
    pub ts_ms: Millis,
    /// The process read (0 in readings from before 0.9.2).
    pub pid: u32,
    /// CPU use since the previous sample, in tenths of a percent of one
    /// core (1000 = one core fully busy; more with several threads).
    pub cpu_tenths: Option<u32>,
    /// User + system CPU time so far.
    pub cpu_time_ms: u64,
    pub resident_bytes: Option<u64>,
    /// Memory the OS charges to the process (Activity Monitor's figure).
    pub footprint_bytes: Option<u64>,
    pub threads: Option<u32>,
    pub open_files: Option<u32>,
    pub sockets: Option<u32>,
}

impl ResourceSample {
    /// CPU as a percentage of one core.
    pub fn cpu_pct(&self) -> Option<f64> {
        self.cpu_tenths.map(|t| f64::from(t) / 10.0)
    }
}

/// One listening socket.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ListenPort {
    pub port: u16,
    /// Bound address (`127.0.0.1`, `0.0.0.0`, `::`).
    pub address: String,
    pub pid: u32,
}

/// A remote endpoint and how many connections go to it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct RemoteCount {
    pub name: String,
    pub service: Option<String>,
    pub connections: u32,
}

/// Listening ports and connection counts of the process (and children).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct NetworkSummary {
    pub listening: Vec<ListenPort>,
    pub inbound_open: u32,
    pub outbound_open: u32,
    /// Most connections first.
    pub top_remotes: Vec<RemoteCount>,
    pub note: Option<String>,
}

/// What runs the code: the language or runtime of a process, as far as
/// earwig can tell. One detection fills it for both the listener list
/// ([`crate::AppInfo::runtime`]; [`crate::AppRuntime`] is this type) and
/// the Overview ([`RuntimeInfo::kind`]), so the two always agree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RuntimeKind {
    Python,
    Node,
    Deno,
    Bun,
    Ruby,
    Java,
    Php,
    Dotnet,
    Go,
    Rust,
    Erlang,
    Perl,
    /// Another compiled program (C, C++, Swift, ...).
    Native,
    #[default]
    #[serde(other)]
    Unknown,
}

impl RuntimeKind {
    pub fn label(self) -> &'static str {
        match self {
            RuntimeKind::Python => "Python",
            RuntimeKind::Node => "Node.js",
            RuntimeKind::Deno => "Deno",
            RuntimeKind::Bun => "Bun",
            RuntimeKind::Ruby => "Ruby",
            RuntimeKind::Java => "Java",
            RuntimeKind::Php => "PHP",
            RuntimeKind::Dotnet => ".NET",
            RuntimeKind::Go => "Go",
            RuntimeKind::Rust => "Rust",
            RuntimeKind::Erlang => "Erlang",
            RuntimeKind::Perl => "Perl",
            RuntimeKind::Native => "native",
            RuntimeKind::Unknown => "unknown",
        }
    }

    /// Short lowercase name for a badge or JSON: `python`, `node`,
    /// `rust`, ...
    pub fn as_str(self) -> &'static str {
        match self {
            RuntimeKind::Python => "python",
            RuntimeKind::Node => "node",
            RuntimeKind::Deno => "deno",
            RuntimeKind::Bun => "bun",
            RuntimeKind::Ruby => "ruby",
            RuntimeKind::Java => "java",
            RuntimeKind::Php => "php",
            RuntimeKind::Dotnet => "dotnet",
            RuntimeKind::Go => "go",
            RuntimeKind::Rust => "rust",
            RuntimeKind::Erlang => "erlang",
            RuntimeKind::Perl => "perl",
            RuntimeKind::Native => "native",
            RuntimeKind::Unknown => "unknown",
        }
    }

    /// Runs scripts (the code is not in the executable).
    pub fn is_interpreted(self) -> bool {
        matches!(
            self,
            RuntimeKind::Python
                | RuntimeKind::Node
                | RuntimeKind::Deno
                | RuntimeKind::Bun
                | RuntimeKind::Ruby
                | RuntimeKind::Java
                | RuntimeKind::Php
                | RuntimeKind::Dotnet
                | RuntimeKind::Erlang
                | RuntimeKind::Perl
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct RuntimeInfo {
    pub kind: RuntimeKind,
    /// `3.12.4`, `v22.3.0`, `go1.22.1`.
    pub version: Option<String>,
    /// The interpreter's path, for interpreted runtimes.
    pub interpreter: Option<String>,
    /// The Python virtual environment, when in one.
    pub venv: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct GitInfo {
    pub branch: Option<String>,
    /// Short commit hash.
    pub commit: Option<String>,
    /// Uncommitted changes to tracked files; `None` when not checked.
    pub dirty: Option<bool>,
    /// The repository's top folder.
    pub root: Option<String>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ProjectInfo {
    pub root: String,
    /// The project's name: its folder's name, as the listener list shows
    /// it ([`crate::AppInfo::project`]).
    pub name: Option<String>,
    /// The name its manifest gives (`package.json`, `pyproject.toml`,
    /// `Cargo.toml`, `go.mod`), when that differs from `name`.
    pub package: Option<String>,
    /// The files that mark the root (`pyproject.toml`, `.git`, ...).
    pub markers: Vec<String>,
    pub git: Option<GitInfo>,
}

impl ProjectInfo {
    /// The name to show under `naming` (the same rule as
    /// [`crate::AppInfo::display_title`]): the manifest's name when naming
    /// by package and it differs, else the folder's.
    pub fn display_name(&self, naming: crate::ProjectNaming) -> Option<&str> {
        match naming {
            crate::ProjectNaming::Package => self.package.as_deref().or(self.name.as_deref()),
            _ => self.name.as_deref(),
        }
    }

    /// The other name, as `(label, name)`: `("Package name", "shop-api")`
    /// when naming by folder, `("Folder", "shop")` when naming by package;
    /// `None` when the two are the same (or there is no manifest name).
    pub fn other_name(&self, naming: crate::ProjectNaming) -> Option<(&'static str, &str)> {
        let pkg = self.package.as_deref()?;
        match naming {
            crate::ProjectNaming::Package => self.name.as_deref().map(|n| ("Folder", n)),
            _ => Some(("Package name", pkg)),
        }
    }
}

/// Debug information of a compiled executable.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct SymbolsInfo {
    /// Symbols in the executable's symbol table (0: stripped).
    pub symbols: Option<u32>,
    /// A `.dSYM` bundle next to the executable (or the path it is in).
    pub dsym: Option<String>,
    /// DWARF in the executable itself.
    pub dwarf_in_binary: bool,
    /// One line: what a profile will show.
    pub summary: String,
}

/// The program's code and project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct CodeSection {
    pub runtime: Option<RuntimeInfo>,
    /// `uvicorn`, `fastapi`, `express`, `vite`, ...
    pub frameworks: Vec<String>,
    pub project: Option<ProjectInfo>,
    pub project_note: Option<String>,
    /// The script or module the interpreter runs (`server.py`, `-m app`).
    pub entry: Option<String>,
    pub symbols: Option<SymbolsInfo>,
    /// Files under the project root the process holds open.
    pub source_files: Vec<String>,
    pub source_note: Option<String>,
}

/// Environment variable names (values are never part of an overview).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct EnvSection {
    pub names: Vec<String>,
    pub note: Option<String>,
}

/// One environment variable, from [`crate::Session::environment`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct EnvVar {
    pub name: String,
    /// `None` when values were not asked for.
    pub value: Option<String>,
    /// The value was replaced by a `[redacted, N chars]` placeholder.
    pub redacted: bool,
}

// ---- environment ------------------------------------------------------

/// Words in a variable name that make its value a secret.
const SECRET_ENV_WORDS: &[&str] = &["PRIVATE", "AUTH", "DSN", "COOKIE", "PASS"];

/// Does a variable with this name hold a secret? The header/query rules
/// of [`crate::redact`] (token, secret, password, api key, credential,
/// signature, session) plus `*_KEY`, `PRIVATE`, `AUTH`, `DSN`, `PASS`.
pub fn is_secret_env(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    crate::redact::is_sensitive_key(name)
        || up.ends_with("_KEY")
        || up == "KEY"
        || SECRET_ENV_WORDS.iter().any(|w| up.contains(w))
}

/// `scheme://user:pass@host` with the password replaced; `None` when the
/// value has no password in it.
fn redact_url_password(value: &str) -> Option<String> {
    let (scheme, rest) = value.split_once("://")?;
    let at = rest.find('@')?;
    let userinfo = &rest[..at];
    if userinfo.contains('/') {
        return None;
    }
    let (user, pass) = userinfo.split_once(':')?;
    if pass.is_empty() {
        return None;
    }
    Some(format!(
        "{scheme}://{user}:[redacted, {} chars]@{}",
        pass.chars().count(),
        &rest[at + 1..]
    ))
}

/// The value to show for a variable: secret-looking names are replaced
/// by `[redacted, N chars]`, and passwords inside URLs
/// (`postgres://u:pw@db`) are cut out. Returns the value and whether it
/// was redacted.
pub fn redact_env(name: &str, value: &str) -> (String, bool) {
    if is_secret_env(name) && !value.is_empty() {
        return (format!("[redacted, {} chars]", value.chars().count()), true);
    }
    match redact_url_password(value) {
        Some(v) => (v, true),
        None => (value.to_string(), false),
    }
}

/// The variables as [`EnvVar`]s: names only, or values (redacted unless
/// `reveal_secrets`). Sorted by name.
pub fn env_vars(env: &[(String, String)], values: bool, reveal_secrets: bool) -> Vec<EnvVar> {
    let mut out: Vec<EnvVar> = env
        .iter()
        .map(|(k, v)| {
            let (value, redacted) = match (values, reveal_secrets) {
                (false, _) => (None, false),
                (true, true) => (Some(v.clone()), false),
                (true, false) => {
                    let (v, r) = redact_env(k, v);
                    (Some(v), r)
                }
            };
            EnvVar {
                name: k.clone(),
                value,
                redacted,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

// ---- KERN_PROCARGS2 ---------------------------------------------------

/// A process's launch, as `sysctl(KERN_PROCARGS2)` gives it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcArgs {
    /// The executable path the kernel recorded at exec.
    pub exec_path: String,
    pub argv: Vec<String>,
    /// The environment at exec (`NAME=value` split at the first `=`).
    pub env: Vec<(String, String)>,
}

/// Parse a `KERN_PROCARGS2` buffer: `argc` (native-endian i32), the exec
/// path, NUL padding, `argc` NUL-terminated arguments, then
/// NUL-terminated `NAME=value` strings up to an empty one (Apple's
/// `apple[]` strings follow and are not environment). `None` when the
/// buffer is too short to hold `argc`.
pub fn parse_procargs2(buf: &[u8]) -> Option<ProcArgs> {
    let argc = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?);
    let argc = usize::try_from(argc).ok()?;
    let mut pos = 4;
    let start = pos;
    while pos < buf.len() && buf[pos] != 0 {
        pos += 1;
    }
    let exec_path = String::from_utf8_lossy(&buf[start..pos]).into_owned();
    while pos < buf.len() && buf[pos] == 0 {
        pos += 1;
    }
    let next = |pos: &mut usize| -> Option<String> {
        if *pos >= buf.len() {
            return None;
        }
        let end = buf[*pos..]
            .iter()
            .position(|b| *b == 0)
            .map_or(buf.len(), |e| *pos + e);
        let s = String::from_utf8_lossy(&buf[*pos..end]).into_owned();
        *pos = end + 1;
        Some(s)
    };
    let mut argv = Vec::with_capacity(argc.min(4096));
    while argv.len() < argc {
        match next(&mut pos) {
            Some(a) => argv.push(a),
            None => break,
        }
    }
    let mut env = Vec::new();
    while let Some(e) = next(&mut pos) {
        if e.is_empty() {
            break;
        }
        match e.split_once('=') {
            Some((k, v)) if !k.is_empty() => env.push((k.to_string(), v.to_string())),
            _ => {}
        }
    }
    Some(ProcArgs {
        exec_path,
        argv,
        env,
    })
}

// ---- runtime and frameworks ---------------------------------------------

fn base_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// The runtime from the executable's path alone (the same rules the
/// listener list uses); `Unknown` when the path names no runtime (a
/// compiled program: see [`binary_runtime`]).
pub fn runtime_from_exe(exe: &str) -> RuntimeKind {
    let base = base_name(exe);
    match crate::listeners::runtime_of(base, base, Some(exe)) {
        RuntimeKind::Native => RuntimeKind::Unknown,
        r => r,
    }
}

/// Rust's standard library leaves its panic machinery and `/rustc/`
/// source paths in every binary.
pub fn has_rust_markers(data: &[u8]) -> bool {
    let has = |needle: &[u8]| data.windows(needle.len()).any(|w| w == needle);
    has(b"rust_panic") || has(b"/rustc/") || has(b"RUST_BACKTRACE")
}

/// The runtime of a compiled program from the start of its file: Go
/// binaries have a `__go_buildinfo` section; Rust ones carry
/// [`has_rust_markers`] (which may lie further in; see
/// [`crate::inspect`], which scans the whole file).
pub fn binary_runtime(head: &[u8]) -> RuntimeKind {
    if macho_section(head, "__go_buildinfo").is_some() {
        RuntimeKind::Go
    } else if has_rust_markers(head) {
        RuntimeKind::Rust
    } else {
        RuntimeKind::Native
    }
}

/// `go1.22.1` from a Go binary's `__go_buildinfo` section (its start).
pub fn go_version(buildinfo: &[u8]) -> Option<String> {
    if !buildinfo.starts_with(b"\xff Go buildinf:") {
        return None;
    }
    let at = buildinfo.windows(4).position(|w| w == b"go1.")?;
    let v: String = buildinfo[at..]
        .iter()
        .take(16)
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'.')
        .map(|b| *b as char)
        .collect();
    (v.len() > 4).then_some(v)
}

/// Frameworks named by the command line, the entry script's imports and
/// the project's dependency files.
pub fn frameworks(argv: &[String], entry_text: Option<&str>, deps_text: &str) -> Vec<String> {
    const KNOWN: &[(&str, &[&str])] = &[
        ("uvicorn", &["uvicorn"]),
        ("gunicorn", &["gunicorn"]),
        ("hypercorn", &["hypercorn"]),
        ("fastapi", &["fastapi"]),
        ("flask", &["flask"]),
        ("django", &["django", "manage.py"]),
        ("starlette", &["starlette"]),
        ("aiohttp", &["aiohttp"]),
        ("celery", &["celery"]),
        ("express", &["express"]),
        ("fastify", &["fastify"]),
        ("koa", &["koa"]),
        ("nestjs", &["@nestjs/core", "nest"]),
        ("next", &["next"]),
        ("vite", &["vite"]),
        ("nodemon", &["nodemon"]),
        ("rails", &["rails", "puma"]),
        ("sinatra", &["sinatra"]),
        ("axum", &["axum"]),
        ("actix-web", &["actix-web", "actix_web"]),
        ("rocket", &["rocket"]),
        ("warp", &["warp"]),
        ("gin", &["gin-gonic"]),
        ("spring", &["spring-boot", "springframework"]),
    ];
    let mut out: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        if !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    };
    // Whole words of the command line: `uvicorn app:app`, `next dev`,
    // `.../node_modules/.bin/vite`.
    let words: Vec<String> = argv
        .iter()
        .flat_map(|a| {
            a.split(['/', ' ', ':', '='])
                .map(|w| {
                    w.trim_end_matches(".py")
                        .trim_end_matches(".js")
                        .to_string()
                })
                .collect::<Vec<_>>()
        })
        .collect();
    for (name, keys) in KNOWN {
        if keys.iter().any(|k| words.iter().any(|w| w == k)) {
            add(name);
        }
    }
    if let Some(text) = entry_text {
        for line in text.lines().take(400) {
            let l = line.trim();
            let module = if let Some(r) = l.strip_prefix("import ") {
                r.split([' ', ',', '.']).next()
            } else if let Some(r) = l.strip_prefix("from ") {
                r.split([' ', '.']).next()
            } else if l.contains("require(") || l.starts_with("import ") {
                l.split(['\'', '"']).nth(1)
            } else {
                None
            };
            if let Some(m) = module {
                for (name, keys) in KNOWN {
                    if keys.contains(&m) {
                        add(name);
                    }
                }
            }
        }
    }
    let deps = deps_text.to_ascii_lowercase();
    for (name, keys) in KNOWN {
        // Quoted names (package.json, pyproject, Cargo.toml keys) only, so
        // a word in a description does not count.
        let quoted = keys.iter().any(|k| {
            deps.contains(&format!("\"{k}\""))
                || deps.contains(&format!("'{k}'"))
                || deps.contains(&format!("\n{k} ="))
                || deps.contains(&format!("\n{k}="))
                || deps.contains(&format!("\n{k}.workspace"))
                || deps.contains(&format!("\n{k}.version"))
                || deps.contains(&format!("\"{k}>"))
                || deps.contains(&format!("\"{k}["))
                || deps.contains(&format!("\"{k}="))
                || deps.lines().any(|l| {
                    let l = l.trim();
                    l == *k || l.starts_with(&format!("{k}==")) || l.starts_with(&format!("{k}>="))
                })
        });
        if quoted {
            add(name);
        }
    }
    out
}

/// The script or module an interpreter runs: the first argument that is
/// not an option (or `-m module`), resolved against `cwd`.
pub fn entry_script(kind: RuntimeKind, argv: &[String], cwd: Option<&Path>) -> Option<String> {
    if !kind.is_interpreted() {
        return None;
    }
    let mut it = argv.iter().skip(1).peekable();
    // Options of the interpreter that take a value.
    let takes_value = |a: &str| {
        matches!(
            a,
            "-W" | "-X" | "-r" | "--require" | "--import" | "-cp" | "-classpath" | "--loader"
        )
    };
    while let Some(a) = it.next() {
        if a == "-m" {
            return it.next().map(|m| format!("-m {m}"));
        }
        if a == "-c" || a == "-e" || a == "--eval" {
            return Some(format!("{a} (inline code)"));
        }
        if a.starts_with('-') {
            if takes_value(a) {
                it.next();
            }
            continue;
        }
        let p = Path::new(a);
        let abs = match cwd {
            Some(c) if p.is_relative() => c.join(p),
            _ => p.to_path_buf(),
        };
        return Some(abs.to_string_lossy().into_owned());
    }
    None
}

// ---- project root, name, git -----------------------------------------------

/// Files and directories that mark a project's root (the listener list
/// and the Overview use the same list).
pub const PROJECT_MARKERS: &[&str] = &[
    "pyproject.toml",
    "package.json",
    "Cargo.toml",
    "go.mod",
    "Gemfile",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "deno.json",
    "setup.py",
    "requirements.txt",
    "Pipfile",
    "composer.json",
    "mix.exs",
    "Package.swift",
    ".git",
];

/// The nearest folder at or above `start` holding a project marker, and
/// the markers it holds. `stop` (the home folder) and `/` are never a
/// project; the search ends there. (A process's project is
/// [`crate::AppInfo::project_root`], which also weighs the script and the
/// executable; this is the plain upward search it uses.)
pub fn find_project_root(start: &Path, stop: Option<&Path>) -> Option<(PathBuf, Vec<String>)> {
    crate::listeners::nearest_marked(start, stop, &|p: &Path| p.exists())
}

fn toml_value<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut in_section = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_section = l == section;
            continue;
        }
        if in_section
            && let Some((k, v)) = l.split_once('=')
            && k.trim() == key
        {
            return Some(v.trim().trim_matches(['"', '\'']));
        }
    }
    None
}

/// The project's name from its manifest (package.json, pyproject.toml,
/// Cargo.toml, go.mod), else the folder's name.
pub fn project_name(root: &Path) -> Option<String> {
    manifest_name(root).or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()))
}

/// The name the project's manifest gives (package.json's `name`,
/// pyproject.toml's `[project]` or `[tool.poetry]` name, Cargo.toml's
/// `[package] name`, go.mod's module), if any. The one place both the
/// listener list ([`crate::AppInfo::package`]) and the Overview
/// ([`ProjectInfo::package`]) read it.
pub fn manifest_name(root: &Path) -> Option<String> {
    let read = |f: &str| std::fs::read_to_string(root.join(f)).ok();
    if let Some(t) = read("package.json")
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&t)
        && let Some(n) = v.get("name").and_then(|n| n.as_str())
    {
        return Some(n.to_string());
    }
    if let Some(t) = read("pyproject.toml")
        && let Some(n) =
            toml_value(&t, "[project]", "name").or_else(|| toml_value(&t, "[tool.poetry]", "name"))
    {
        return Some(n.to_string());
    }
    if let Some(t) = read("Cargo.toml")
        && let Some(n) = toml_value(&t, "[package]", "name")
    {
        return Some(n.to_string());
    }
    if let Some(t) = read("go.mod")
        && let Some(m) = t.lines().find_map(|l| l.trim().strip_prefix("module "))
    {
        return Some(m.trim().to_string());
    }
    None
}

/// [`manifest_name`] for a process whose executable is `exe`: a Cargo
/// workspace root names no package, so its name is then the `[package]
/// name` of the member that builds `exe` (as [`deps_text_for`] finds it).
pub fn manifest_name_for(root: &Path, exe: Option<&Path>) -> Option<String> {
    if let Some(n) = manifest_name(root) {
        return Some(n);
    }
    let bin = exe?.file_name()?.to_string_lossy().into_owned();
    let read = |dir: &Path| {
        std::fs::read_to_string(dir.join("Cargo.toml"))
            .ok()
            .filter(|t| t.len() < 512 * 1024)
    };
    let root_toml = read(root)?;
    cargo_workspace_members(root, &root_toml)
        .into_iter()
        .find_map(|m| {
            let t = read(&m)?;
            cargo_builds(&m, &t, &bin)
                .then(|| toml_value(&t, "[package]", "name").map(str::to_string))
                .flatten()
        })
}

/// The text of the project's dependency files (for framework hints).
pub fn deps_text(root: &Path) -> String {
    let mut s = String::new();
    for f in [
        "package.json",
        "pyproject.toml",
        "requirements.txt",
        "Cargo.toml",
        "go.mod",
        "Gemfile",
    ] {
        if let Ok(meta) = std::fs::metadata(root.join(f))
            && meta.len() < 512 * 1024
            && let Ok(t) = std::fs::read_to_string(root.join(f))
        {
            s.push('\n');
            s.push_str(&t);
        }
    }
    s
}

/// [`deps_text`] for a process whose executable is `exe`. In a Cargo
/// workspace the dependencies live in the member crates, not in the root
/// `Cargo.toml` (`axum = { workspace = true }` in `crates/server`): the
/// text then has the `Cargo.toml` of the member that builds `exe` (its
/// package or a `[[bin]]` named like the executable, or
/// `src/bin/<name>.rs`) instead of the root's, or every member's when
/// none matches. Elsewhere it is [`deps_text`].
pub fn deps_text_for(root: &Path, exe: Option<&Path>) -> String {
    let manifest = root.join("Cargo.toml");
    let Some(root_toml) = std::fs::read_to_string(&manifest)
        .ok()
        .filter(|t| t.len() < 512 * 1024)
    else {
        return deps_text(root);
    };
    let members = cargo_workspace_members(root, &root_toml);
    if members.is_empty() {
        return deps_text(root);
    }
    let bin = exe
        .and_then(|e| e.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    let read = |dir: &Path| {
        std::fs::read_to_string(dir.join("Cargo.toml"))
            .ok()
            .filter(|t| t.len() < 512 * 1024)
    };
    // The root itself may be a package of the workspace.
    let mut crates: Vec<(PathBuf, String)> = Vec::new();
    if toml_value(&root_toml, "[package]", "name").is_some() {
        crates.push((root.to_path_buf(), root_toml.clone()));
    }
    for m in members {
        if let Some(t) = read(&m) {
            crates.push((m, t));
        }
    }
    let owner = bin
        .as_deref()
        .and_then(|b| crates.iter().find(|(dir, t)| cargo_builds(dir, t, b)));
    let mut s = deps_text(root);
    // The root's manifest stays only when it builds the binary.
    if owner.is_some_and(|(dir, _)| dir.as_path() != root) {
        s = s.replacen(&root_toml, "", 1);
    }
    match owner {
        Some((dir, t)) if dir.as_path() != root => {
            s.push('\n');
            s.push_str(t);
        }
        Some(_) => {}
        None => {
            for (dir, t) in &crates {
                if dir.as_path() != root {
                    s.push('\n');
                    s.push_str(t);
                }
            }
        }
    }
    s
}

/// Does the crate in `dir` (manifest `toml`) build a binary named `bin`?
fn cargo_builds(dir: &Path, toml: &str, bin: &str) -> bool {
    if toml_value(toml, "[package]", "name") == Some(bin) {
        return true;
    }
    // `[[bin]]` tables: `name = "..."`.
    let mut in_bin = false;
    for line in toml.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_bin = l == "[[bin]]";
            continue;
        }
        if in_bin
            && let Some((k, v)) = l.split_once('=')
            && k.trim() == "name"
            && v.trim().trim_matches(['"', '\'']) == bin
        {
            return true;
        }
    }
    dir.join("src/bin").join(format!("{bin}.rs")).is_file()
        || dir.join("src/bin").join(bin).join("main.rs").is_file()
}

/// The member folders of the Cargo workspace whose root manifest is
/// `toml` (`[workspace] members = [...]`, with `*` patterns expanded),
/// without `exclude`d ones. At most 256.
fn cargo_workspace_members(root: &Path, toml: &str) -> Vec<PathBuf> {
    let list = |key: &str| -> Vec<String> {
        let mut in_ws = false;
        let mut collecting = false;
        let mut text = String::new();
        for line in toml.lines() {
            // Drop comments (a `#` inside a quoted path is not expected).
            let l = line.split('#').next().unwrap_or("").trim();
            if !collecting && l.starts_with('[') {
                in_ws = l == "[workspace]";
                continue;
            }
            if collecting {
                text.push_str(l);
                if l.contains(']') {
                    break;
                }
                continue;
            }
            if in_ws
                && let Some((k, v)) = l.split_once('=')
                && k.trim() == key
            {
                text.push_str(v.trim());
                if v.contains(']') {
                    break;
                }
                collecting = true;
            }
        }
        text.trim()
            .trim_start_matches('[')
            .split(']')
            .next()
            .unwrap_or("")
            .split(',')
            .map(|m| m.trim().trim_matches(['"', '\'']).to_string())
            .filter(|m| !m.is_empty())
            .collect()
    };
    let exclude: Vec<PathBuf> = list("exclude").iter().map(|e| root.join(e)).collect();
    let mut out: Vec<PathBuf> = Vec::new();
    for pattern in list("members") {
        let mut dirs = vec![root.to_path_buf()];
        for part in Path::new(&pattern).components() {
            let part = part.as_os_str().to_string_lossy();
            if part.contains('*') || part.contains('?') {
                dirs = dirs
                    .iter()
                    .flat_map(|d| {
                        std::fs::read_dir(d)
                            .into_iter()
                            .flatten()
                            .flatten()
                            .filter(|e| e.path().is_dir())
                            .filter(|e| wildcard(&part, &e.file_name().to_string_lossy()))
                            .map(|e| e.path())
                            .collect::<Vec<_>>()
                    })
                    .collect();
                dirs.sort();
            } else {
                for d in &mut dirs {
                    d.push(part.as_ref());
                }
            }
        }
        for d in dirs {
            if out.len() < 256 && !exclude.contains(&d) && !out.contains(&d) {
                out.push(d);
            }
        }
    }
    out
}

/// `*` (any run of characters) and `?` (one character) matching.
fn wildcard(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// The git directory for a work tree: `.git` itself, or the folder a
/// `.git` file (`gitdir: ...`, worktrees and submodules) points at.
fn git_dir(worktree: &Path) -> Option<PathBuf> {
    let dot = worktree.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let target = text.trim().strip_prefix("gitdir:")?.trim();
    let p = Path::new(target);
    Some(if p.is_relative() {
        worktree.join(p)
    } else {
        p.to_path_buf()
    })
}

/// The commit a ref names, from loose refs or `packed-refs`.
fn resolve_ref(common: &Path, git: &Path, name: &str) -> Option<String> {
    for dir in [git, common] {
        if let Ok(t) = std::fs::read_to_string(dir.join(name)) {
            let t = t.trim();
            if t.len() >= 7 && t.chars().all(|c| c.is_ascii_hexdigit()) {
                return Some(t.to_string());
            }
        }
    }
    let packed = std::fs::read_to_string(common.join("packed-refs")).ok()?;
    packed.lines().find_map(|l| {
        let (hash, r) = l.split_once(' ')?;
        (r.trim() == name).then(|| hash.to_string())
    })
}

/// Branch and commit of the repository containing `start`, read from the
/// `.git` files directly (no `git` run). `dirty` is left `None`; see
/// [`git_dirty`].
pub fn git_info(start: &Path, stop: Option<&Path>) -> Option<GitInfo> {
    let mut dir = Some(start);
    let worktree = loop {
        let d = dir?;
        if d.join(".git").exists() {
            break d.to_path_buf();
        }
        if stop.is_some_and(|s| s == d) || d == Path::new("/") {
            return None;
        }
        dir = d.parent();
    };
    let mut info = GitInfo {
        root: Some(worktree.to_string_lossy().into_owned()),
        ..GitInfo::default()
    };
    let Some(git) = git_dir(&worktree) else {
        info.note = Some("the .git file does not name a git directory".into());
        return Some(info);
    };
    // Linked worktrees keep refs in the main repository (`commondir`).
    let common = std::fs::read_to_string(git.join("commondir"))
        .ok()
        .map(|c| {
            let p = Path::new(c.trim());
            if p.is_relative() {
                git.join(p)
            } else {
                p.to_path_buf()
            }
        })
        .unwrap_or_else(|| git.clone());
    match std::fs::read_to_string(git.join("HEAD")) {
        Ok(head) => {
            let head = head.trim();
            if let Some(r) = head.strip_prefix("ref:") {
                let r = r.trim();
                info.branch = Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_string());
                info.commit =
                    resolve_ref(&common, &git, r).map(|c| c[..c.len().min(9)].to_string());
                if info.commit.is_none() {
                    info.note = Some("no commits on this branch yet".into());
                }
            } else if head.len() >= 7 {
                info.branch = Some("(detached HEAD)".into());
                info.commit = Some(head[..head.len().min(9)].to_string());
            }
        }
        Err(e) => info.note = Some(format!("cannot read .git/HEAD: {e}")),
    }
    Some(info)
}

/// Whether tracked files have uncommitted changes: `git status
/// --porcelain --untracked-files=no` with optional locks off (so it never
/// writes the index), killed after `timeout`. `Err` says why not known.
pub fn git_dirty(root: &Path, timeout: std::time::Duration) -> Result<bool, String> {
    use std::process::{Command, Stdio};
    let git = [
        "/usr/bin/git",
        "/opt/homebrew/bin/git",
        "/usr/local/bin/git",
    ]
    .into_iter()
    .find(|p| Path::new(p).exists())
    .ok_or("git not found")?;
    let mut child = Command::new(git)
        .arg("-C")
        .arg(root)
        .args([
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--untracked-files=no",
        ])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let mut out = String::new();
                if let Some(mut o) = child.stdout.take() {
                    use std::io::Read;
                    let _ = o.read_to_string(&mut out);
                }
                return if st.success() {
                    Ok(!out.trim().is_empty())
                } else {
                    Err(format!("git status exited with {st}"))
                };
            }
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "git status took longer than {}s",
                    timeout.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

// ---- source files -------------------------------------------------------

/// Folders under a project that hold dependencies or build output, not
/// the project's own code.
const NOT_OWN_CODE: &[&str] = &[
    "/node_modules/",
    "/.venv/",
    "/venv/",
    "/.git/",
    "/target/",
    "/__pycache__/",
    "/site-packages/",
    "/.next/",
    "/dist/",
    "/build/",
];

/// Of the files a process holds open, those that are the project's own
/// (under `root`, outside dependency and build folders). Sorted, deduped.
pub fn own_source_files(root: &Path, open: &[String]) -> Vec<String> {
    let root = root.to_string_lossy();
    let prefix = format!("{}/", root.trim_end_matches('/'));
    let mut out: Vec<String> = open
        .iter()
        .filter(|p| p.starts_with(&prefix))
        .filter(|p| {
            let rel = format!("/{}", &p[prefix.len()..]);
            !NOT_OWN_CODE.iter().any(|d| rel.contains(d))
        })
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out
}

// ---- Mach-O symbols -------------------------------------------------------

const MH_MAGIC_64: u32 = 0xfeed_facf;
const FAT_MAGIC: u32 = 0xcafe_babe;
const LC_SYMTAB: u32 = 0x2;
const LC_SEGMENT_64: u32 = 0x19;

/// What the Mach-O header says: the symbol count and whether a `__DWARF`
/// segment is present. Fat binaries: the first slice. `None` when `head`
/// (the start of the file, 256 KB is plenty) is not Mach-O.
pub fn macho_symbols(head: &[u8]) -> Option<(u32, bool)> {
    let be32 = |o: usize| -> Option<u32> {
        Some(u32::from_be_bytes(head.get(o..o + 4)?.try_into().ok()?))
    };
    let le32 = |o: usize| -> Option<u32> {
        Some(u32::from_le_bytes(head.get(o..o + 4)?.try_into().ok()?))
    };
    let mut base = 0usize;
    if be32(0)? == FAT_MAGIC {
        // fat_header, then fat_arch { cputype, cpusubtype, offset, size, align }.
        base = be32(16)? as usize;
    }
    if le32(base)? != MH_MAGIC_64 {
        return None;
    }
    let ncmds = le32(base + 16)? as usize;
    let mut off = base + 32;
    let mut nsyms = 0;
    let mut dwarf = false;
    for _ in 0..ncmds.min(512) {
        let cmd = le32(off)?;
        let size = le32(off + 4)? as usize;
        if size < 8 {
            break;
        }
        match cmd {
            LC_SYMTAB => nsyms = le32(off + 12)?,
            LC_SEGMENT_64 => {
                let name = head.get(off + 8..off + 24)?;
                if name.starts_with(b"__DWARF") {
                    dwarf = true;
                }
            }
            _ => {}
        }
        off += size;
    }
    Some((nsyms, dwarf))
}

/// File offset and size of a section (`__go_buildinfo`) in a 64-bit
/// Mach-O (fat: the first slice), from the header in `head`.
pub fn macho_section(head: &[u8], name: &str) -> Option<(u64, u64)> {
    let be32 = |o: usize| -> Option<u32> {
        Some(u32::from_be_bytes(head.get(o..o + 4)?.try_into().ok()?))
    };
    let le32 = |o: usize| -> Option<u32> {
        Some(u32::from_le_bytes(head.get(o..o + 4)?.try_into().ok()?))
    };
    let le64 = |o: usize| -> Option<u64> {
        Some(u64::from_le_bytes(head.get(o..o + 8)?.try_into().ok()?))
    };
    let mut base = 0usize;
    if be32(0)? == FAT_MAGIC {
        base = be32(16)? as usize;
    }
    if le32(base)? != MH_MAGIC_64 {
        return None;
    }
    let ncmds = le32(base + 16)? as usize;
    let mut off = base + 32;
    for _ in 0..ncmds.min(512) {
        let cmd = le32(off)?;
        let size = le32(off + 4)? as usize;
        if size < 8 {
            return None;
        }
        if cmd == LC_SEGMENT_64 {
            // segment_command_64 is 72 bytes, then nsects section_64s of
            // 80: sectname[16], segname[16], addr, size, offset, ...
            let nsects = le32(off + 64)? as usize;
            for i in 0..nsects.min(256) {
                let sect = off + 72 + i * 80;
                let sname = head.get(sect..sect + 16)?;
                let end = sname.iter().position(|b| *b == 0).unwrap_or(16);
                if &sname[..end] == name.as_bytes() {
                    let size = le64(sect + 40)?;
                    let offset = u64::from(le32(sect + 48)?);
                    return Some((base as u64 + offset, size));
                }
            }
        }
        off += size;
    }
    None
}

/// File offset and size of a section (`.go.buildinfo`, `.rodata`) in a
/// 64-bit little-endian ELF (Linux): the header, then the section headers
/// and their names, read with `read_at(offset, size)` (bounded: at most
/// 4,096 sections and 1 MB of names). None for anything else.
pub fn elf_section(read_at: &mut dyn FnMut(u64, u64) -> Vec<u8>, name: &str) -> Option<(u64, u64)> {
    const SHDR: usize = 64;
    let h = read_at(0, 64);
    if h.get(0..6)? != b"\x7fELF\x02\x01" {
        return None;
    }
    let le16 = |b: &[u8], o: usize| -> Option<u16> {
        Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
    };
    let le32 = |b: &[u8], o: usize| -> Option<u32> {
        Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
    };
    let le64 = |b: &[u8], o: usize| -> Option<u64> {
        Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
    };
    let shoff = le64(&h, 0x28)?;
    let shentsize = usize::from(le16(&h, 0x3A)?);
    let shnum = usize::from(le16(&h, 0x3C)?);
    let shstrndx = usize::from(le16(&h, 0x3E)?);
    if shentsize < SHDR || shnum == 0 || shnum > 4096 || shstrndx >= shnum {
        return None;
    }
    let table = read_at(shoff, (shnum * shentsize) as u64);
    // Elf64_Shdr: name u32, type u32, flags u64, addr u64, offset u64,
    // size u64, ...
    let header = |i: usize| -> Option<(u32, u64, u64)> {
        let at = i * shentsize;
        Some((
            le32(&table, at)?,
            le64(&table, at + 24)?,
            le64(&table, at + 32)?,
        ))
    };
    let (_, str_off, str_size) = header(shstrndx)?;
    let names = read_at(str_off, str_size.min(1024 * 1024));
    (0..shnum).find_map(|i| {
        let (n, off, size) = header(i)?;
        let start = names.get(n as usize..)?;
        let end = start.iter().position(|b| *b == 0)?;
        (&start[..end] == name.as_bytes()).then_some((off, size))
    })
}

/// Debug information of a native executable: its own header, a `.dSYM`
/// next to it, and what a profile will show as a result.
pub fn symbols_info(exe: &Path, head: &[u8]) -> SymbolsInfo {
    let (symbols, dwarf) = match macho_symbols(head) {
        Some((n, d)) => (Some(n), d),
        None => (None, false),
    };
    let dsym = {
        let mut p = exe.as_os_str().to_owned();
        p.push(".dSYM");
        let p = PathBuf::from(p);
        p.is_dir().then(|| p.to_string_lossy().into_owned())
    };
    let summary = match (symbols, dwarf, &dsym) {
        (None, _, _) => "not a Mach-O executable earwig can read".to_string(),
        (Some(0), _, None) => {
            "stripped: no symbols, profiles show addresses (`??? +offset`)".to_string()
        }
        (Some(_), true, _) | (Some(_), _, Some(_)) => {
            "symbols and debug info (.dSYM or DWARF): profiles show functions with file:line"
                .to_string()
        }
        (Some(_), false, None) => {
            let debug_build = exe.to_string_lossy().contains("/target/debug/");
            if debug_build {
                "symbols; debug info in the build's object files: profiles show functions (file:line while the build folder exists)".to_string()
            } else {
                "symbols but no .dSYM: profiles show function names without file:line".to_string()
            }
        }
    };
    SymbolsInfo {
        symbols,
        dsym,
        dwarf_in_binary: dwarf,
        summary,
    }
}

/// Python: the virtual environment of an interpreter path
/// (`<venv>/bin/python3`, marked by `pyvenv.cfg`) and the version it
/// records.
pub fn python_venv(
    interpreter: &str,
    env: &[(String, String)],
) -> (Option<String>, Option<String>) {
    let from_path = Path::new(interpreter)
        .parent()
        .and_then(Path::parent)
        .filter(|d| d.join("pyvenv.cfg").is_file())
        .map(Path::to_path_buf);
    let venv = from_path.or_else(|| {
        env.iter()
            .find(|(k, _)| k == "VIRTUAL_ENV")
            .map(|(_, v)| PathBuf::from(v))
    });
    let version = venv.as_ref().and_then(|v| {
        let cfg = std::fs::read_to_string(v.join("pyvenv.cfg")).ok()?;
        cfg.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            matches!(k.trim(), "version" | "version_info").then(|| v.trim().to_string())
        })
    });
    (venv.map(|v| v.to_string_lossy().into_owned()), version)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// A temporary folder tree, removed on drop.
    struct Tree(PathBuf);

    impl Tree {
        fn new(name: &str) -> Tree {
            let d = std::env::temp_dir().join(format!(
                "earwig-ov-{name}-{}-{}",
                std::process::id(),
                crate::model::now_ms()
            ));
            std::fs::create_dir_all(&d).unwrap();
            Tree(d.canonicalize().unwrap())
        }
        fn file(&self, rel: &str, text: &str) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
            p
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn procargs(argv: &[&str], env: &[&str], exec: &str) -> Vec<u8> {
        let mut b = (argv.len() as i32).to_ne_bytes().to_vec();
        b.extend_from_slice(exec.as_bytes());
        b.extend_from_slice(&[0, 0, 0, 0]);
        for a in argv {
            b.extend_from_slice(a.as_bytes());
            b.push(0);
        }
        for e in env {
            b.extend_from_slice(e.as_bytes());
            b.push(0);
        }
        b.push(0);
        b.extend_from_slice(b"ptr_munge=0x1234\0main_stack=\0");
        b
    }

    #[test]
    fn procargs2_splits_argv_and_env_and_stops_before_apple_strings() {
        let buf = procargs(
            &[".venv/bin/python3", "server.py", "--port", "8000"],
            &["HOME=/Users/me", "PATH=/usr/bin:/bin", "EMPTY=", "A=b=c"],
            "/Users/me/app/.venv/bin/python3",
        );
        let p = parse_procargs2(&buf).unwrap();
        assert_eq!(p.exec_path, "/Users/me/app/.venv/bin/python3");
        assert_eq!(
            p.argv,
            s(&[".venv/bin/python3", "server.py", "--port", "8000"])
        );
        assert_eq!(
            p.env,
            vec![
                ("HOME".into(), "/Users/me".into()),
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("EMPTY".into(), String::new()),
                ("A".into(), "b=c".into()),
            ]
        );
        // Truncated and garbage buffers never panic.
        assert!(parse_procargs2(&[1, 0]).is_none());
        for cut in 0..buf.len() {
            let _ = parse_procargs2(&buf[..cut]);
        }
        let p = parse_procargs2(&(-3i32).to_ne_bytes()).is_none();
        assert!(p);
        let huge = (i32::MAX).to_ne_bytes();
        assert_eq!(parse_procargs2(&huge).unwrap().argv.len(), 0);
    }

    #[test]
    fn env_redaction_by_name_and_url_password() {
        for secret in [
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
            "GITHUB_TOKEN",
            "OPENAI_API_KEY",
            "DB_PASSWORD",
            "STRIPE_KEY",
            "SENTRY_DSN",
            "PRIVATE_KEY_PEM",
            "BASIC_AUTH",
            "PGPASS",
        ] {
            assert!(is_secret_env(secret), "{secret}");
            let (v, r) = redact_env(secret, "abcdef");
            assert_eq!((v.as_str(), r), ("[redacted, 6 chars]", true), "{secret}");
        }
        for plain in ["HOME", "PATH", "PORT", "VIRTUAL_ENV", "LANG", "KEYBOARD"] {
            assert!(!is_secret_env(plain), "{plain}");
        }
        let (v, r) = redact_env("DATABASE_URL", "postgres://app:hunter2@db:5432/x");
        assert!(r);
        assert_eq!(v, "postgres://app:[redacted, 7 chars]@db:5432/x");
        assert_eq!(redact_env("HOME", "/Users/me"), ("/Users/me".into(), false));
        assert_eq!(
            redact_env("URL", "https://example.com/a@b"),
            ("https://example.com/a@b".into(), false)
        );
        let env = vec![
            ("Z_TOKEN".to_string(), "t0k3n".to_string()),
            ("HOME".to_string(), "/h".to_string()),
        ];
        let names = env_vars(&env, false, false);
        assert_eq!(names[0].name, "HOME");
        assert!(names.iter().all(|e| e.value.is_none()));
        let shown = env_vars(&env, true, false);
        assert_eq!(shown[1].value.as_deref(), Some("[redacted, 5 chars]"));
        assert!(shown[1].redacted && !shown[0].redacted);
        let revealed = env_vars(&env, true, true);
        assert_eq!(revealed[1].value.as_deref(), Some("t0k3n"));
    }

    /// A 64-bit Mach-O header with one segment holding one section whose
    /// contents follow the header.
    fn macho_with_section(name: &str, contents: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
        b.extend_from_slice(&[0; 12]);
        b.extend_from_slice(&1u32.to_le_bytes()); // ncmds
        b.extend_from_slice(&[0; 12]);
        let cmd_size = 72 + 80;
        b.extend_from_slice(&LC_SEGMENT_64.to_le_bytes());
        b.extend_from_slice(&(cmd_size as u32).to_le_bytes());
        b.extend_from_slice(b"__DATA\0\0\0\0\0\0\0\0\0\0");
        b.extend_from_slice(&[0; 40]); // vmaddr .. maxprot/initprot
        b.extend_from_slice(&1u32.to_le_bytes()); // nsects (offset 64)
        b.extend_from_slice(&[0; 4]); // flags
        let data_at = 32 + cmd_size;
        let mut sect = [0u8; 80];
        sect[..name.len()].copy_from_slice(name.as_bytes());
        sect[16..22].copy_from_slice(b"__DATA");
        sect[40..48].copy_from_slice(&(contents.len() as u64).to_le_bytes());
        sect[48..52].copy_from_slice(&(data_at as u32).to_le_bytes());
        b.extend_from_slice(&sect);
        b.extend_from_slice(contents);
        b
    }

    #[test]
    fn runtime_detection() {
        assert_eq!(runtime_from_exe("/usr/bin/python3"), RuntimeKind::Python);
        assert_eq!(
            runtime_from_exe(
                "/opt/homebrew/Cellar/python@3.12/3.12.4/Frameworks/Python.framework/Versions/3.12/Resources/Python.app/Contents/MacOS/Python"
            ),
            RuntimeKind::Python
        );
        assert_eq!(
            runtime_from_exe("/Users/me/.venv/bin/python3.12"),
            RuntimeKind::Python
        );
        assert_eq!(
            runtime_from_exe("/opt/homebrew/bin/node"),
            RuntimeKind::Node
        );
        assert_eq!(runtime_from_exe("/usr/bin/ruby"), RuntimeKind::Ruby);
        assert_eq!(runtime_from_exe("/x/java"), RuntimeKind::Java);
        assert_eq!(runtime_from_exe("/x/orders-api"), RuntimeKind::Unknown);
        // A Mach-O with a __go_buildinfo section.
        let go = macho_with_section(
            "__go_buildinfo",
            b"\xff Go buildinf:\x08\x02junkgo1.22.1\x00more",
        );
        assert_eq!(binary_runtime(&go), RuntimeKind::Go);
        let (off, size) = macho_section(&go, "__go_buildinfo").unwrap();
        let sect = &go[off as usize..(off + size) as usize];
        assert_eq!(go_version(sect).as_deref(), Some("go1.22.1"));
        // The magic as a mere string (this test binary has it) is not Go.
        assert_eq!(
            binary_runtime(b"....\xff Go buildinf:....runtime.gopanic"),
            RuntimeKind::Native
        );
        assert_eq!(
            binary_runtime(b"....rust_panic....library/std/src/panicking.rs"),
            RuntimeKind::Rust
        );
        assert_eq!(binary_runtime(b"plain C program"), RuntimeKind::Native);
        assert_eq!(go_version(b"go1.22 without magic"), None);
        for cut in 0..go.len() {
            let _ = macho_section(&go[..cut], "__go_buildinfo");
        }
    }

    #[test]
    fn frameworks_from_argv_imports_and_deps() {
        let f = frameworks(&s(&["python", "-m", "uvicorn", "app:app"]), None, "");
        assert_eq!(f, s(&["uvicorn"]));
        let f = frameworks(
            &s(&["/usr/bin/python3", "server.py"]),
            Some("import os\nimport uvicorn\nfrom fastapi import FastAPI\n"),
            "",
        );
        assert_eq!(f, s(&["uvicorn", "fastapi"]));
        let f = frameworks(
            &s(&["node", "/p/node_modules/.bin/vite"]),
            None,
            r#"{"dependencies": {"express": "^4.19.0"}, "description": "a koa-like thing"}"#,
        );
        assert_eq!(f, s(&["vite", "express"]));
        let f = frameworks(
            &s(&["python", "manage.py", "runserver"]),
            None,
            "Django==5.0\nrequests\n",
        );
        assert_eq!(f, s(&["django"]));
        assert!(frameworks(&s(&["./server"]), None, "").is_empty());
    }

    #[test]
    fn entry_script_skips_interpreter_options() {
        let cwd = Path::new("/Users/me/app");
        assert_eq!(
            entry_script(
                RuntimeKind::Python,
                &s(&["python3", "-u", "-X", "dev", "server.py", "--port", "8000"]),
                Some(cwd)
            )
            .as_deref(),
            Some("/Users/me/app/server.py")
        );
        assert_eq!(
            entry_script(
                RuntimeKind::Python,
                &s(&["python", "-m", "http.server"]),
                Some(cwd)
            )
            .as_deref(),
            Some("-m http.server")
        );
        assert_eq!(
            entry_script(
                RuntimeKind::Node,
                &s(&["node", "--inspect", "-r", "dotenv/config", "/srv/index.js"]),
                Some(cwd)
            )
            .as_deref(),
            Some("/srv/index.js")
        );
        assert_eq!(
            entry_script(RuntimeKind::Rust, &s(&["./server"]), Some(cwd)),
            None
        );
        assert_eq!(
            entry_script(RuntimeKind::Python, &s(&["python"]), Some(cwd)),
            None
        );
    }

    #[test]
    fn frameworks_of_a_cargo_workspace_member_that_builds_the_binary() {
        let t = Tree::new("cargo-ws");
        // A virtual workspace: the root has no dependencies of its own; the
        // shared versions are in [workspace.dependencies].
        t.file(
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\n  \"crates/*\", # all\n  \"tools/cli\",\n]\nexclude = [\"crates/old\"]\n\n[workspace.dependencies]\naxum = \"0.8\"\nwarp = \"0.3\"\ntokio = { version = \"1\" }\n",
        );
        t.file(
            "crates/api/Cargo.toml",
            "[package]\nname = \"shop-api\"\nversion = \"0.1.0\"\n\n[dependencies]\naxum = { workspace = true }\ntokio.workspace = true\n",
        );
        t.file(
            "crates/worker/Cargo.toml",
            "[package]\nname = \"worker\"\n\n[[bin]]\nname = \"jobs\"\npath = \"src/main.rs\"\n\n[dependencies]\nwarp.workspace = true\n",
        );
        t.file(
            "crates/old/Cargo.toml",
            "[package]\nname = \"old\"\n[dependencies]\nrocket = \"0.5\"\n",
        );
        t.file(
            "tools/cli/Cargo.toml",
            "[package]\nname = \"cli\"\n[dependencies]\nactix-web.workspace = true\n",
        );
        t.file("tools/cli/src/bin/admin.rs", "fn main() {}\n");
        let fw = |exe: Option<&str>| {
            let exe = exe.map(|e| t.0.join("target/debug").join(e));
            let deps = deps_text_for(&t.0, exe.as_deref());
            frameworks(&s(&["./x"]), None, &deps)
        };
        // The package named like the binary, `workspace = true`.
        assert_eq!(fw(Some("shop-api")), s(&["axum"]));
        // A [[bin]] name, `dep.workspace = true`.
        assert_eq!(fw(Some("jobs")), s(&["warp"]));
        // src/bin/<name>.rs.
        assert_eq!(fw(Some("admin")), s(&["actix-web"]));
        // No owner found: every member (not the excluded one) as hints.
        assert_eq!(fw(Some("unknown")), s(&["axum", "actix-web", "warp"]));
        // The package name of a virtual workspace is its member's.
        let name = |exe: &str| manifest_name_for(&t.0, Some(&t.0.join("target/release").join(exe)));
        assert_eq!(name("shop-api").as_deref(), Some("shop-api"));
        assert_eq!(name("jobs").as_deref(), Some("worker"));
        assert_eq!(name("admin").as_deref(), Some("cli"));
        assert_eq!(name("unknown"), None);
        assert_eq!(manifest_name_for(&t.0, None), None);
        assert_eq!(fw(None), s(&["axum", "actix-web", "warp"]));
        // The workspace root's own package builds it: its manifest counts.
        let t2 = Tree::new("cargo-root-pkg");
        t2.file(
            "Cargo.toml",
            "[package]\nname = \"server\"\n[dependencies]\naxum = \"0.8\"\n[workspace]\nmembers = [\"lib\"]\n",
        );
        t2.file(
            "lib/Cargo.toml",
            "[package]\nname = \"lib\"\n[dependencies]\nrocket = \"0.5\"\n",
        );
        let deps = deps_text_for(&t2.0, Some(&t2.0.join("target/release/server")));
        assert_eq!(frameworks(&s(&["./server"]), None, &deps), s(&["axum"]));
        // Not a workspace: the plain project files.
        let t3 = Tree::new("cargo-plain");
        t3.file(
            "Cargo.toml",
            "[package]\nname = \"p\"\n[dependencies]\nrocket = \"0.5\"\n",
        );
        assert_eq!(deps_text_for(&t3.0, None), deps_text(&t3.0));
        assert!(wildcard("crates-*", "crates-a") && !wildcard("a?c", "abbc"));
    }

    #[test]
    fn project_root_name_and_deps_on_fixture_trees() {
        let t = Tree::new("proj");
        t.file(
            "pyproject.toml",
            "[build-system]\nname = \"nope\"\n[project]\nname = \"apiserver\"\ndependencies = [\"fastapi>=0.110\", \"uvicorn[standard]\"]\n",
        );
        std::fs::create_dir_all(t.0.join("src/api")).unwrap();
        let (root, markers) = find_project_root(&t.0.join("src/api"), None).unwrap();
        assert_eq!(root, t.0);
        assert_eq!(markers, s(&["pyproject.toml"]));
        assert_eq!(project_name(&root).as_deref(), Some("apiserver"));
        let deps = deps_text(&root);
        let f = frameworks(&s(&["python3", "main.py"]), None, &deps);
        assert!(
            f.contains(&"fastapi".to_string()) && f.contains(&"uvicorn".to_string()),
            "{f:?}"
        );

        // Nearest marker wins (a package inside a monorepo).
        let t2 = Tree::new("mono");
        t2.file("package.json", r#"{"name": "monorepo"}"#);
        t2.file("apps/web/package.json", r#"{"name": "@acme/web"}"#);
        let (root, _) = find_project_root(&t2.0.join("apps/web"), None).unwrap();
        assert_eq!(project_name(&root).as_deref(), Some("@acme/web"));
        t2.file(
            "crates/x/Cargo.toml",
            "[package]\nname = \"x-server\"\nversion = \"0.1.0\"\n",
        );
        assert_eq!(
            project_name(&t2.0.join("crates/x")).as_deref(),
            Some("x-server")
        );
        t2.file("svc/go.mod", "module github.com/acme/svc\n\ngo 1.22\n");
        assert_eq!(
            project_name(&t2.0.join("svc")).as_deref(),
            Some("github.com/acme/svc")
        );
        // The search stops at `stop`.
        let t3 = Tree::new("none");
        std::fs::create_dir_all(t3.0.join("a/b")).unwrap();
        assert!(find_project_root(&t3.0.join("a/b"), Some(&t3.0)).is_none());
    }

    #[test]
    fn git_state_from_fixture_git_dirs() {
        let t = Tree::new("git");
        t.file(".git/HEAD", "ref: refs/heads/feature/login\n");
        t.file(
            ".git/refs/heads/feature/login",
            "0123456789abcdef0123456789abcdef01234567\n",
        );
        std::fs::create_dir_all(t.0.join("src")).unwrap();
        let g = git_info(&t.0.join("src"), None).unwrap();
        assert_eq!(g.branch.as_deref(), Some("feature/login"));
        assert_eq!(g.commit.as_deref(), Some("012345678"));
        assert_eq!(g.root.as_deref(), Some(t.0.to_str().unwrap()));
        assert_eq!(g.dirty, None);

        // Packed refs.
        let t = Tree::new("packed");
        t.file(".git/HEAD", "ref: refs/heads/main\n");
        t.file(
            ".git/packed-refs",
            "# pack-refs with: peeled fully-peeled sorted\nfedcba9876543210fedcba9876543210fedcba98 refs/heads/main\n",
        );
        assert_eq!(
            git_info(&t.0, None).unwrap().commit.as_deref(),
            Some("fedcba987")
        );

        // Detached HEAD.
        let t = Tree::new("detached");
        t.file(".git/HEAD", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n");
        let g = git_info(&t.0, None).unwrap();
        assert_eq!(g.branch.as_deref(), Some("(detached HEAD)"));
        assert_eq!(g.commit.as_deref(), Some("aaaaaaaaa"));

        // A linked worktree: `.git` is a file; refs live in the common dir.
        let main = Tree::new("main");
        main.file(
            ".git/refs/heads/ux",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n",
        );
        main.file(".git/worktrees/wt/HEAD", "ref: refs/heads/ux\n");
        main.file(".git/worktrees/wt/commondir", "../..\n");
        let wt = Tree::new("wt");
        wt.file(
            ".git",
            &format!("gitdir: {}\n", main.0.join(".git/worktrees/wt").display()),
        );
        let g = git_info(&wt.0, None).unwrap();
        assert_eq!(g.branch.as_deref(), Some("ux"));
        assert_eq!(g.commit.as_deref(), Some("bbbbbbbbb"));

        // An unborn branch says so.
        let t = Tree::new("unborn");
        t.file(".git/HEAD", "ref: refs/heads/main\n");
        let g = git_info(&t.0, None).unwrap();
        assert_eq!(g.note.as_deref(), Some("no commits on this branch yet"));

        // No repository at all.
        let t = Tree::new("norepo");
        assert!(git_info(&t.0, Some(&t.0)).is_none());
    }

    #[test]
    fn own_source_files_skip_dependencies() {
        let open = s(&[
            "/p/app/server.py",
            "/p/app/.venv/lib/python3.12/site-packages/uvicorn/main.py",
            "/p/app/data/app.db",
            "/p/app/node_modules/x/index.js",
            "/p/other/file.py",
            "/p/app/server.py",
        ]);
        assert_eq!(
            own_source_files(Path::new("/p/app"), &open),
            s(&["/p/app/data/app.db", "/p/app/server.py"])
        );
    }

    #[test]
    fn macho_header_symbols_and_dwarf() {
        // A minimal 64-bit Mach-O: header, LC_SEGMENT_64 __DWARF, LC_SYMTAB.
        let mut b = Vec::new();
        b.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
        b.extend_from_slice(&[0; 12]);
        b.extend_from_slice(&2u32.to_le_bytes()); // ncmds
        b.extend_from_slice(&[0; 12]);
        // segment command (72 bytes)
        b.extend_from_slice(&LC_SEGMENT_64.to_le_bytes());
        b.extend_from_slice(&72u32.to_le_bytes());
        let mut name = *b"__DWARF\0\0\0\0\0\0\0\0\0";
        name[15] = 0;
        b.extend_from_slice(&name);
        b.extend_from_slice(&[0; 48]);
        // symtab (24 bytes)
        b.extend_from_slice(&LC_SYMTAB.to_le_bytes());
        b.extend_from_slice(&24u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&1234u32.to_le_bytes());
        b.extend_from_slice(&[0; 8]);
        assert_eq!(macho_symbols(&b), Some((1234, true)));
        // Fat wrapper pointing at the slice.
        let mut fat = Vec::new();
        fat.extend_from_slice(&FAT_MAGIC.to_be_bytes());
        fat.extend_from_slice(&1u32.to_be_bytes());
        fat.extend_from_slice(&[0; 8]);
        fat.extend_from_slice(&64u32.to_be_bytes()); // offset
        fat.resize(64, 0);
        fat.extend_from_slice(&b);
        assert_eq!(macho_symbols(&fat), Some((1234, true)));
        assert_eq!(macho_symbols(b"#!/bin/sh\n"), None);
        for cut in 0..b.len() {
            let _ = macho_symbols(&b[..cut]);
        }
        let info = symbols_info(Path::new("/nonexistent/x"), &b);
        assert!(info.summary.contains("debug info"), "{}", info.summary);
        let mut stripped = b.clone();
        stripped[32..36].copy_from_slice(&0u32.to_le_bytes()); // not a segment any more
        let _ = symbols_info(Path::new("/nonexistent/x"), &stripped);
    }

    /// A minimal ELF: header, `.rodata` holding a Rust marker, the
    /// section names, and three section headers (null, .rodata,
    /// .shstrtab).
    fn tiny_elf() -> Vec<u8> {
        let rodata = b"..rust_panic..";
        let names = b"\0.rodata\0.shstrtab\0";
        let mut b = vec![0u8; 64];
        b[0..6].copy_from_slice(b"\x7fELF\x02\x01");
        let rodata_at = b.len() as u64;
        b.extend_from_slice(rodata);
        let names_at = b.len() as u64;
        b.extend_from_slice(names);
        let shoff = b.len() as u64;
        b[0x28..0x30].copy_from_slice(&shoff.to_le_bytes());
        b[0x3A..0x3C].copy_from_slice(&64u16.to_le_bytes());
        b[0x3C..0x3E].copy_from_slice(&3u16.to_le_bytes());
        b[0x3E..0x40].copy_from_slice(&2u16.to_le_bytes());
        for (name, off, size) in [
            (0u32, 0u64, 0u64),
            (1, rodata_at, rodata.len() as u64),
            (9, names_at, names.len() as u64),
        ] {
            let mut sh = [0u8; 64];
            sh[0..4].copy_from_slice(&name.to_le_bytes());
            sh[24..32].copy_from_slice(&off.to_le_bytes());
            sh[32..40].copy_from_slice(&size.to_le_bytes());
            b.extend_from_slice(&sh);
        }
        b
    }

    #[test]
    fn elf_sections_are_found_by_name_and_junk_is_none() {
        let b = tiny_elf();
        let mut read = |off: u64, size: u64| -> Vec<u8> {
            let s = (off as usize).min(b.len());
            let e = (off.saturating_add(size) as usize).min(b.len());
            b[s..e].to_vec()
        };
        let (off, size) = elf_section(&mut read, ".rodata").expect(".rodata");
        assert!(has_rust_markers(&read(off, size)));
        assert_eq!(elf_section(&mut read, ".go.buildinfo"), None);
        // Mach-O, scripts and every cut of the ELF: None or a section,
        // never a panic.
        let mut script = |_: u64, _: u64| b"#!/bin/sh\n".to_vec();
        assert_eq!(elf_section(&mut script, ".rodata"), None);
        for cut in 0..b.len() {
            let part = &b[..cut];
            let mut read = |off: u64, size: u64| -> Vec<u8> {
                let s = (off as usize).min(part.len());
                let e = (off.saturating_add(size) as usize).min(part.len());
                part[s..e].to_vec()
            };
            let _ = elf_section(&mut read, ".rodata");
        }
    }

    #[test]
    fn python_venv_from_pyvenv_cfg() {
        let t = Tree::new("venv");
        t.file(
            ".venv/pyvenv.cfg",
            "home = /usr/bin\nversion_info = 3.12.4.final.0\n",
        );
        t.file(".venv/bin/python3", "");
        let (venv, version) = python_venv(t.0.join(".venv/bin/python3").to_str().unwrap(), &[]);
        assert_eq!(venv.as_deref(), Some(t.0.join(".venv").to_str().unwrap()));
        assert_eq!(version.as_deref(), Some("3.12.4.final.0"));
        let (venv, _) = python_venv(
            "/usr/bin/python3",
            &[("VIRTUAL_ENV".into(), "/x/env".into())],
        );
        assert_eq!(venv.as_deref(), Some("/x/env"));
        assert_eq!(python_venv("/usr/bin/python3", &[]), (None, None));
    }

    #[test]
    fn stream_descriptions() {
        assert_eq!(
            StdStream::new(StreamKind::Terminal, Some("/dev/ttys012".into())).describe(),
            "terminal /dev/ttys012"
        );
        let mut p = StdStream::new(StreamKind::Pipe, None);
        p.peer = Some(ProcBrief {
            pid: 7,
            name: "tee".into(),
            ..ProcBrief::default()
        });
        assert_eq!(p.describe(), "pipe to tee (7)");
        assert_eq!(StdStream::default().describe(), "unknown");
    }
}
