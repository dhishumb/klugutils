//! What a listening process *is*, for people: the project it belongs to,
//! its runtime, a short label from its command line, and a category (your
//! projects, developer tools, apps, system).
//!
//! [`AppInfo::classify`] is pure: it reads the process's name, command
//! line, executable and working directory, and asks a callback whether a
//! path exists (to find project markers such as `Cargo.toml`), so it can be
//! tested with any directory tree. [`crate::ListenerScanner`] fills it in
//! for real processes, cached per (pid, start time).

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::Millis;
use crate::overview::{PROJECT_MARKERS, RuntimeKind};

/// Which group a listener belongs in.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AppCategory {
    /// Something the user is building: runs from (or in) a project
    /// directory under their home folder.
    Project,
    /// Developer tools and services: databases, container VMs, local
    /// model servers, language servers, editors' helpers, AI CLI tools.
    #[default]
    Tool,
    /// An application bundle (`.app`) that is not a developer tool.
    App,
    /// macOS itself (`/System`, `/usr/libexec`, Apple daemons).
    System,
}

impl AppCategory {
    /// Every category, in the order the window lists them.
    pub const ALL: [AppCategory; 4] = [
        AppCategory::Project,
        AppCategory::Tool,
        AppCategory::App,
        AppCategory::System,
    ];

    /// A group heading: "Your projects", "Developer tools", ...
    pub fn label(self) -> &'static str {
        match self {
            AppCategory::Project => "Your projects",
            AppCategory::Tool => "Developer tools",
            AppCategory::App => "Apps",
            AppCategory::System => "System",
        }
    }

    /// The JSON name (`project`, `tool`, `app`, `system`).
    pub fn as_str(self) -> &'static str {
        match self {
            AppCategory::Project => "project",
            AppCategory::Tool => "tool",
            AppCategory::App => "app",
            AppCategory::System => "system",
        }
    }

    /// The category named `s` (as [`AppCategory::as_str`] writes it).
    pub fn parse(s: &str) -> Option<AppCategory> {
        AppCategory::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

/// The language or runtime a process runs on: the same type as the
/// Overview's [`RuntimeKind`], so the list and the Overview cannot
/// disagree. Classification never leaves it `Unknown`: a program it
/// cannot place is `Native`.
pub type AppRuntime = RuntimeKind;

/// Runs a script (whose path says more than the interpreter's).
fn is_interpreter(r: AppRuntime) -> bool {
    !matches!(
        r,
        AppRuntime::Go
            | AppRuntime::Rust
            | AppRuntime::Native
            | AppRuntime::Dotnet
            | AppRuntime::Unknown
    )
}

/// What earwig knows about the app behind a listener. Filled in by
/// [`crate::list_listeners`] and [`crate::ListenerScanner`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AppInfo {
    pub category: AppCategory,
    /// What to call it: the project's name for your projects, the bundle
    /// name for apps (`Google Drive`), else the process name.
    pub title: String,
    /// A short label from the command line: `server.py`, `uvicorn
    /// app:app`, `vite`, `next dev`, `ollama serve`. Empty when the
    /// command line says nothing more than the name.
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub runtime: AppRuntime,
    /// The project's name (its directory's name), also for tools working
    /// in a project (an AI CLI started there).
    #[serde(default)]
    pub project: Option<String>,
    /// The name the project's manifest gives (`Cargo.toml`'s
    /// `[package] name`, `package.json`'s `name`, `pyproject.toml`,
    /// `go.mod`'s module), when it has one; also when it equals
    /// `project`. See [`AppInfo::display_title`].
    #[serde(default)]
    pub package: Option<String>,
    /// The project's directory.
    #[serde(default)]
    pub project_root: Option<String>,
    /// Working directory, when readable (the user's own processes).
    #[serde(default)]
    pub cwd: Option<String>,
    /// Path of the executable, when known.
    #[serde(default)]
    pub exe: Option<String>,
    /// When the process started.
    #[serde(default)]
    pub started_ms: Option<Millis>,
}

/// The facts [`AppInfo::classify`] works from.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessFacts<'a> {
    /// Process name (`python3.13`, `ControlCenter`).
    pub name: &'a str,
    /// Command line, arguments joined by spaces (may be empty).
    pub command: &'a str,
    /// Absolute path of the executable.
    pub exe: Option<&'a str>,
    /// Working directory.
    pub cwd: Option<&'a str>,
    /// The user's home directory; projects are looked for under it.
    pub home: Option<&'a str>,
}

/// Executable names (lowercase) of developer tools and services. A
/// process with one of these names is a tool even when started in a
/// project directory.
const TOOL_NAMES: &[&str] = &[
    // Local model servers.
    "ollama",
    "llama-server",
    "lms",
    // Containers and VMs.
    "podman",
    "gvproxy",
    "vfkit",
    "krunkit",
    "docker",
    "dockerd",
    "containerd",
    "colima",
    "limactl",
    "lima",
    "orbstack",
    "kind",
    "minikube",
    "kubectl",
    "k3s",
    "qemu-system-aarch64",
    "qemu-system-x86_64",
    // Databases and queues.
    "postgres",
    "postmaster",
    "mysqld",
    "mariadbd",
    "redis-server",
    "valkey-server",
    "mongod",
    "memcached",
    "clickhouse",
    "clickhouse-server",
    "elasticsearch",
    "opensearch",
    "nats-server",
    "etcd",
    "minio",
    "localstack",
    "temporal",
    "consul",
    "vault",
    "influxd",
    "cockroach",
    "surreal",
    // Web servers, tunnels, observability.
    "nginx",
    "httpd",
    "ngrok",
    "cloudflared",
    "tailscaled",
    "syncthing",
    "otelcol",
    "otelcol-contrib",
    "jaeger",
    "jaeger-all-in-one",
    "prometheus",
    "grafana",
    "grafana-server",
    "mitmproxy",
    "mitmweb",
    "earwig",
    // Language servers.
    "rust-analyzer",
    "gopls",
    "typescript-language-server",
    "tsserver",
    "pyright",
    "pylsp",
    "jdtls",
    "clangd",
    "sourcekit-lsp",
    "lua-language-server",
    // Editors and their helpers.
    "code",
    "code helper",
    "code helper (plugin)",
    "cursor",
    "cursor helper",
    "cursor helper (plugin)",
    "zed",
    "nvim",
    "vim",
    "emacs",
    "idea",
    "pycharm",
    "webstorm",
    "goland",
    "rustrover",
    "clion",
    "xcode",
    // AI CLI tools.
    "claude",
    "codex",
    "gemini",
    "aider",
    "copilot",
    "cursor-agent",
    "goose",
    "opencode",
    "amp",
];

/// App bundles (by name prefix) that are developer tools.
const TOOL_BUNDLES: &[&str] = &[
    "Podman Desktop",
    "Docker",
    "OrbStack",
    "Rancher Desktop",
    "Visual Studio Code",
    "Cursor",
    "Zed",
    "Windsurf",
    "Postman",
    "Insomnia",
    "LM Studio",
    "Ollama",
    "TablePlus",
    "DBeaver",
    "Xcode",
    "IntelliJ IDEA",
    "PyCharm",
    "WebStorm",
    "GoLand",
    "RustRover",
    "CLion",
    "DataGrip",
    "Android Studio",
    "Sublime Text",
    "iTerm",
    "Warp",
    "Ghostty",
    "Claude",
    "ChatGPT",
];

/// Process names of Apple daemons and agents (for when the executable's
/// path is not known).
const SYSTEM_NAMES: &[&str] = &[
    "rapportd",
    "ControlCenter",
    "sharingd",
    "AirPlayXPCHelper",
    "mDNSResponder",
    "launchd",
    "remoted",
    "cupsd",
    "screensharingd",
    "ARDAgent",
    "UniversalControl",
    "identityservicesd",
    "WiFiAgent",
    "netbiosd",
    "kdc",
    "CommCenter",
    "apsd",
    "bluetoothd",
    "coreaudiod",
    "SystemUIServer",
];

/// Executable locations that belong to macOS.
const SYSTEM_PREFIXES: &[&str] = &[
    "/System/",
    "/usr/libexec/",
    "/usr/sbin/",
    "/sbin/",
    "/usr/bin/",
    "/bin/",
    "/Library/Apple/",
];

/// The longest label kept (characters); longer ones end with `…`.
const LABEL_MAX: usize = 40;

/// How projects are named for people: after their folder (the default)
/// or after the package name their manifest gives. The detection is the
/// same either way ([`AppInfo::project`] and [`AppInfo::package`] carry
/// both); this only picks which one is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProjectNaming {
    /// The project's folder: `apiserver` for `~/src/apiserver`.
    #[default]
    Folder,
    /// The manifest's name (`shop-api` from `Cargo.toml`), else the
    /// folder.
    Package,
}

impl ProjectNaming {
    /// `folder` or `package`.
    pub fn as_str(self) -> &'static str {
        match self {
            ProjectNaming::Folder => "folder",
            ProjectNaming::Package => "package",
        }
    }

    /// The inverse of [`ProjectNaming::as_str`].
    pub fn parse(s: &str) -> Option<ProjectNaming> {
        match s {
            "folder" => Some(ProjectNaming::Folder),
            "package" => Some(ProjectNaming::Package),
            _ => None,
        }
    }

    /// For people: `Folder`, `Package name`.
    pub fn label(self) -> &'static str {
        match self {
            ProjectNaming::Folder => "Folder",
            ProjectNaming::Package => "Package name",
        }
    }
}

impl AppInfo {
    /// What to call the app under `naming`: [`AppInfo::title`], except
    /// that one of your projects is called by its manifest's name
    /// ([`AppInfo::package`]) when naming by package and it has one.
    pub fn display_title(&self, naming: ProjectNaming) -> &str {
        match (naming, self.category, self.package.as_deref()) {
            (ProjectNaming::Package, AppCategory::Project, Some(p)) if !p.is_empty() => p,
            _ => &self.title,
        }
    }

    /// Work out what a process is from its facts. `exists` says whether a
    /// path exists (used to find project markers; give `Path::exists` for
    /// the real file system).
    pub fn classify(facts: &ProcessFacts<'_>, exists: &dyn Fn(&Path) -> bool) -> AppInfo {
        AppInfo::classify_with(facts, exists, &|_: &Path| None)
    }

    /// [`AppInfo::classify`], with `probe` telling a compiled program's
    /// runtime from its executable (Go build info, Rust's standard
    /// library) when its name, location and project do not. It is asked
    /// only for your projects and developer tools.
    pub fn classify_with(
        facts: &ProcessFacts<'_>,
        exists: &dyn Fn(&Path) -> bool,
        probe: &dyn Fn(&Path) -> Option<AppRuntime>,
    ) -> AppInfo {
        let argv = split_command(facts.command, facts.exe);
        let exe = facts
            .exe
            .map(str::to_string)
            .or_else(|| argv.first().filter(|a| a.starts_with('/')).cloned());
        let base = exe
            .as_deref()
            .map(basename)
            .filter(|b| !b.is_empty())
            .unwrap_or(facts.name)
            .to_string();
        let runtime0 = runtime_of(facts.name, &base, exe.as_deref());
        let home = facts.home.map(Path::new);
        let cwd = facts.cwd.map(Path::new);
        let script = if is_interpreter(runtime0) {
            script_arg(runtime0, &argv)
        } else {
            None
        };
        let root = find_project(
            runtime0,
            exe.as_deref(),
            argv.first().map(String::as_str),
            script.as_deref(),
            cwd,
            home,
            exists,
        );
        let project = root
            .as_ref()
            .map(|r| basename(&r.to_string_lossy()).to_string());
        let bundle = exe.as_deref().and_then(bundle_name);
        let interpreter = is_interpreter(runtime0);
        let lower = base.to_lowercase();
        let name_lower = facts.name.to_lowercase();
        let is_tool = TOOL_NAMES.contains(&lower.as_str())
            || TOOL_NAMES.contains(&name_lower.as_str())
            || bundle
                .as_deref()
                .is_some_and(|b| TOOL_BUNDLES.iter().any(|t| b.starts_with(t)))
            || is_global_tool_script(script.as_deref(), root.as_deref());
        let is_system = !interpreter
            && (exe
                .as_deref()
                .is_some_and(|e| SYSTEM_PREFIXES.iter().any(|p| e.starts_with(p)))
                || (exe.is_none() && SYSTEM_NAMES.contains(&facts.name)));
        // An interpreter in a bundle (Python.app) is still the script's.
        let in_bundle = bundle.is_some() && !interpreter;
        let category = if is_tool {
            AppCategory::Tool
        } else if is_system {
            AppCategory::System
        } else if root.is_some() && (!in_bundle || exe_under(exe.as_deref(), root.as_deref())) {
            AppCategory::Project
        } else if in_bundle {
            AppCategory::App
        } else {
            AppCategory::Tool
        };
        // The project's language only for a program of the project (not
        // for a tool that merely runs there).
        let own = category == AppCategory::Project
            && (exe.is_none() || exe_under(exe.as_deref(), root.as_deref()));
        let runtime = match runtime0 {
            AppRuntime::Native => {
                match native_runtime(exe.as_deref(), root.as_deref().filter(|_| own), exists) {
                    AppRuntime::Native
                        if matches!(category, AppCategory::Project | AppCategory::Tool) =>
                    {
                        exe.as_deref()
                            .and_then(|e| probe(Path::new(e)))
                            .unwrap_or(AppRuntime::Native)
                    }
                    r => r,
                }
            }
            r => r,
        };
        let title = match category {
            AppCategory::Project => project.clone().unwrap_or_else(|| facts.name.to_string()),
            AppCategory::App | AppCategory::Tool if bundle.is_some() && !interpreter => {
                bundle.clone().unwrap_or_default()
            }
            _ if !facts.name.is_empty() => facts.name.to_string(),
            _ => base.clone(),
        };
        let mut label = label_of(runtime0, &argv, &base, script.as_deref());
        if label == title {
            label.clear();
        }
        AppInfo {
            category,
            title,
            label,
            runtime,
            project,
            package: None,
            project_root: root.map(|r| r.to_string_lossy().into_owned()),
            cwd: facts.cwd.map(str::to_string),
            exe,
            started_ms: None,
        }
    }
}

/// The last path component.
fn basename(p: &str) -> &str {
    p.trim_end_matches('/').rsplit('/').next().unwrap_or(p)
}

/// The command line as arguments. When it starts with the executable's
/// path (which may contain spaces: `/Applications/Google Drive.app/...`),
/// that path is the first argument; the rest splits on spaces.
fn split_command(command: &str, exe: Option<&str>) -> Vec<String> {
    let command = command.trim();
    if command.is_empty() {
        return exe.map(|e| vec![e.to_string()]).unwrap_or_default();
    }
    if let Some(e) = exe
        && let Some(rest) = command.strip_prefix(e)
        && (rest.is_empty() || rest.starts_with(' '))
    {
        let mut v = vec![e.to_string()];
        v.extend(rest.split_whitespace().map(str::to_string));
        return v;
    }
    // A bundle path with spaces and no known executable: keep the path
    // whole up to the bundle's executable.
    if let Some(i) = command.find(".app/Contents/MacOS/") {
        let after = i + ".app/Contents/MacOS/".len();
        let end = command[after..]
            .find(" -")
            .map_or(command.len(), |j| after + j);
        let mut v = vec![command[..end].to_string()];
        v.extend(command[end..].split_whitespace().map(str::to_string));
        return v;
    }
    command.split_whitespace().map(str::to_string).collect()
}

/// The runtime from the process and executable names (and a few
/// telling paths); `Native` when they name none.
pub(crate) fn runtime_of(name: &str, base: &str, exe: Option<&str>) -> AppRuntime {
    let candidates = [base.to_lowercase(), name.to_lowercase()];
    for n in &candidates {
        let n = n.as_str();
        let r = if n.starts_with("python") || n == "pypy" || n.starts_with("pypy3") {
            Some(AppRuntime::Python)
        } else if n == "node" || n == "nodejs" || n.starts_with("next-server") {
            Some(AppRuntime::Node)
        } else if n == "bun" {
            Some(AppRuntime::Bun)
        } else if n == "deno" {
            Some(AppRuntime::Deno)
        } else if n.starts_with("ruby") || n == "puma" {
            Some(AppRuntime::Ruby)
        } else if n == "java" {
            Some(AppRuntime::Java)
        } else if n.starts_with("php") {
            Some(AppRuntime::Php)
        } else if n == "dotnet" {
            Some(AppRuntime::Dotnet)
        } else if n == "beam.smp" || n == "erl" {
            Some(AppRuntime::Erlang)
        } else if n == "perl" {
            Some(AppRuntime::Perl)
        } else {
            None
        };
        if let Some(r) = r {
            return r;
        }
    }
    if exe.is_some_and(|e| e.contains("/Python.framework/")) {
        return AppRuntime::Python;
    }
    if exe.is_some_and(|e| e.contains("/go-build")) {
        return AppRuntime::Go;
    }
    AppRuntime::Native
}

/// A compiled program's language, from where it lives.
fn native_runtime(
    exe: Option<&str>,
    root: Option<&Path>,
    exists: &dyn Fn(&Path) -> bool,
) -> AppRuntime {
    if exe.is_some_and(|e| e.contains("/target/debug/") || e.contains("/target/release/")) {
        return AppRuntime::Rust;
    }
    if exe.is_some_and(|e| e.contains("/go-build")) {
        return AppRuntime::Go;
    }
    match root {
        Some(r) if exists(&r.join("Cargo.toml")) => AppRuntime::Rust,
        Some(r) if exists(&r.join("go.mod")) => AppRuntime::Go,
        _ => AppRuntime::Native,
    }
}

/// Options of an interpreter that take the next argument as their value.
fn takes_value(runtime: AppRuntime, flag: &str) -> bool {
    match runtime {
        AppRuntime::Python => matches!(flag, "-W" | "-X" | "-Q"),
        AppRuntime::Node | AppRuntime::Bun | AppRuntime::Deno => matches!(
            flag,
            "-r" | "--require" | "--import" | "--loader" | "--experimental-loader" | "--env-file"
        ),
        AppRuntime::Java => matches!(
            flag,
            "-cp" | "-classpath" | "--class-path" | "-p" | "--module-path"
        ),
        AppRuntime::Ruby => matches!(flag, "-I" | "-r"),
        _ => false,
    }
}

/// What an interpreter runs: `-m module` (Python) as `-m module`, `-jar
/// file`, else the first argument that is not an option.
fn script_arg(runtime: AppRuntime, argv: &[String]) -> Option<String> {
    let mut it = argv.iter().skip(1).peekable();
    while let Some(a) = it.next() {
        if (runtime == AppRuntime::Python && a == "-m")
            || (runtime == AppRuntime::Java && a == "-jar")
        {
            return it.next().map(|m| format!("{a} {m}"));
        }
        if matches!(a.as_str(), "-c" | "-e" | "--eval") {
            return None;
        }
        if a.starts_with('-') {
            if takes_value(runtime, a) {
                it.next();
            }
            continue;
        }
        // `deno run main.ts`, `bun run dev`.
        if matches!(runtime, AppRuntime::Deno | AppRuntime::Bun)
            && matches!(a.as_str(), "run" | "serve")
        {
            continue;
        }
        return Some(a.clone());
    }
    None
}

/// The npm package a script belongs to, when it runs from `node_modules`:
/// `.../node_modules/.bin/vite` and `.../node_modules/vite/bin/vite.js`
/// are `vite`; `.../node_modules/next/dist/bin/next` is `next`.
fn npm_package(script: &str) -> Option<String> {
    let i = script.rfind("node_modules/")?;
    let rest = &script[i + "node_modules/".len()..];
    let mut parts = rest.split('/');
    let first = parts.next()?;
    if first == ".bin" {
        return parts.next().map(str::to_string);
    }
    if first.starts_with('@') {
        return parts.next().map(str::to_string);
    }
    Some(first.to_string())
}

/// A word that reads as a subcommand or an app spec: `serve`, `dev`,
/// `app:app`, `shop.main:app`.
fn plain_word(a: &str) -> bool {
    !a.is_empty()
        && a.len() <= 24
        && !a.starts_with('-')
        && !a.contains('/')
        && !a.contains('=')
        && a.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

fn shorten(s: String) -> String {
    if s.chars().count() <= LABEL_MAX {
        return s;
    }
    let mut t: String = s.chars().take(LABEL_MAX - 1).collect();
    t.push('\u{2026}');
    t
}

/// A short label from the command line.
fn label_of(runtime: AppRuntime, argv: &[String], base: &str, script: Option<&str>) -> String {
    // The argument right after `needle`, unless it is an option.
    let after = |needle: &str| -> Option<&String> {
        let i = argv.iter().position(|a| a == needle)?;
        argv.get(i + 1).filter(|a| !a.starts_with('-'))
    };
    if is_interpreter(runtime) {
        let Some(script) = script else {
            return String::new();
        };
        // `-m uvicorn app:app` -> `uvicorn app:app`; `-jar x.jar` -> `x.jar`.
        if let Some(m) = script.strip_prefix("-m ") {
            let next = after(m).filter(|a| plain_word(a));
            return shorten(match next {
                Some(n) => format!("{m} {n}"),
                None => m.to_string(),
            });
        }
        if let Some(j) = script.strip_prefix("-jar ") {
            return shorten(basename(j).to_string());
        }
        let name = if runtime == AppRuntime::Java {
            script.rsplit('.').next().unwrap_or(script).to_string()
        } else {
            npm_package(script).unwrap_or_else(|| basename(script).to_string())
        };
        // A script that is a command (`uvicorn`, `vite`, `next`) reads
        // better with its subcommand or app (`uvicorn app:app`, `next dev`).
        let is_file = name.contains('.');
        let next = after(script).filter(|a| plain_word(a) && !is_file);
        return shorten(match next {
            Some(n) => format!("{name} {n}"),
            None => name,
        });
    }
    // A program: its name as started (`claude`, not the versioned file
    // it runs), with a subcommand (`ollama serve`).
    let prog = argv
        .first()
        .map(|a| basename(a))
        .filter(|a| !a.is_empty())
        .unwrap_or(base);
    match argv.get(1) {
        Some(sub) if plain_word(sub) && !sub.contains(':') && !sub.contains('.') => {
            shorten(format!("{prog} {sub}"))
        }
        _ => shorten(prog.to_string()),
    }
}

/// The outermost `.app` bundle's name: `/Applications/Google
/// Drive.app/Contents/MacOS/Google Drive` is `Google Drive`.
fn bundle_name(exe: &str) -> Option<String> {
    let i = exe.find(".app/")?;
    let start = exe[..i].rfind('/').map_or(0, |j| j + 1);
    Some(exe[start..i].to_string())
}

/// A node script run from a global install (`~/.npm-global`, homebrew's
/// `lib/node_modules`) rather than from a project.
fn is_global_tool_script(script: Option<&str>, root: Option<&Path>) -> bool {
    let Some(s) = script else { return false };
    if !s.contains("node_modules/") {
        return false;
    }
    match root {
        Some(r) => !Path::new(s).starts_with(r),
        None => true,
    }
}

fn exe_under(exe: Option<&str>, root: Option<&Path>) -> bool {
    matches!((exe, root), (Some(e), Some(r)) if Path::new(e).starts_with(r))
}

/// `p` made absolute against `cwd`, with `.` and `..` resolved lexically.
fn absolute(p: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let path = Path::new(p);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd?.join(path)
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    Some(out)
}

/// Whether `dir` may be a project: inside the home folder (see
/// [`home_place`]), or outside it anywhere but the system's own
/// directories (scratch projects in `/tmp` and the per-user temporary
/// folder count; `/usr`, `/opt`, `/Library`, ... do not).
fn project_place(dir: &Path, home: Option<&Path>) -> bool {
    if let Some(h) = home
        && dir.starts_with(h)
    {
        return home_place(dir, h);
    }
    let hidden = dir
        .components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'));
    if hidden || dir.parent().is_none() {
        return false;
    }
    let s = dir.to_string_lossy();
    let scratch = [
        "/tmp/",
        "/private/tmp/",
        "/var/folders/",
        "/private/var/folders/",
    ];
    if scratch.iter().any(|p| s.starts_with(p)) {
        return true;
    }
    let system = [
        "/System",
        "/usr",
        "/opt",
        "/Library",
        "/Applications",
        "/private",
        "/var",
        "/etc",
        "/bin",
        "/sbin",
        "/cores",
        "/dev",
    ];
    !system.iter().any(|p| dir.starts_with(p)) && dir != Path::new("/Users")
}

/// Whether `dir`, in the home folder `home`, may be a project: strictly
/// inside it and not in a hidden directory or `~/Library` /
/// `~/Applications` (where installed tools live).
fn home_place(dir: &Path, home: &Path) -> bool {
    let Ok(rel) = dir.strip_prefix(home) else {
        return false;
    };
    let mut comps = rel.components().peekable();
    if comps.peek().is_none() {
        return false;
    }
    let first = rel
        .components()
        .next()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .unwrap_or_default();
    if matches!(first.as_str(), "Library" | "Applications") {
        return false;
    }
    !rel.components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
}

/// The nearest directory at or above `start` holding a project marker
/// ([`PROJECT_MARKERS`]), with the markers it holds. `stop` (the home
/// folder) and `/` are never a project; the search ends there.
pub(crate) fn nearest_marked(
    start: &Path,
    stop: Option<&Path>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<(PathBuf, Vec<String>)> {
    for dir in start.ancestors().take(32) {
        if stop.is_some_and(|h| dir == h) || dir.parent().is_none() {
            return None;
        }
        let markers = markers_at(dir, exists);
        if !markers.is_empty() {
            return Some((dir.to_path_buf(), markers));
        }
    }
    None
}

/// The project markers `dir` holds.
pub(crate) fn markers_at(dir: &Path, exists: &dyn Fn(&Path) -> bool) -> Vec<String> {
    PROJECT_MARKERS
        .iter()
        .filter(|m| exists(&dir.join(m)))
        .map(|m| m.to_string())
        .collect()
}

/// The nearest marked directory at or above `start`, when it may be a
/// project ([`project_place`]).
fn marked_ancestor(
    start: &Path,
    home: Option<&Path>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let (dir, _) = nearest_marked(start, home, exists)?;
    project_place(&dir, home).then_some(dir)
}

/// The project directory of a binary built under `<root>/target/`.
fn target_root(exe: &Path) -> Option<PathBuf> {
    // `<root>/target/<profile>/<binary>` (or `target/<triple>/<profile>/`).
    let comps: Vec<Component> = exe.components().collect();
    let i = comps
        .iter()
        .rposition(|c| c.as_os_str() == "target")
        .filter(|&i| i > 1 && i + 2 < comps.len())?;
    Some(comps[..i].iter().collect())
}

/// The project a process belongs to: for a script, the script's (or the
/// interpreter's, for a virtualenv) project; for a program, the project it
/// was built in; else the working directory's project. A script or a
/// virtualenv's interpreter outside any marked project, run from a
/// directory in the home folder, counts that directory as the project.
fn find_project(
    runtime: AppRuntime,
    exe: Option<&str>,
    argv0: Option<&str>,
    script: Option<&str>,
    cwd: Option<&Path>,
    home: Option<&Path>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut starts: Vec<PathBuf> = Vec::new();
    if is_interpreter(runtime) {
        if let Some(s) = script.filter(|s| !s.starts_with("-m ") && !s.starts_with("-jar "))
            && let Some(p) = absolute(s, cwd)
        {
            starts.push(p.parent().map(Path::to_path_buf).unwrap_or(p));
        }
        if let Some(j) = script.and_then(|s| s.strip_prefix("-jar "))
            && let Some(p) = absolute(j, cwd)
        {
            starts.push(p.parent().map(Path::to_path_buf).unwrap_or(p));
        }
        // A virtualenv's interpreter: `<project>/.venv/bin/python3`.
        if let Some(a) = argv0.filter(|a| a.contains('/'))
            && let Some(p) = absolute(a, cwd)
        {
            starts.push(p.parent().map(Path::to_path_buf).unwrap_or(p));
        }
    } else if let Some(e) = exe {
        let e = Path::new(e);
        if let Some(r) = target_root(e).filter(|r| project_place(r, home)) {
            return Some(r);
        }
        if let Some(parent) = e.parent() {
            starts.push(parent.to_path_buf());
        }
    }
    if let Some(c) = cwd {
        starts.push(c.to_path_buf());
    }
    for s in &starts {
        if let Some(r) = marked_ancestor(s, home, exists) {
            return Some(r);
        }
    }
    // Interpreters: an unmarked directory in the home folder still names
    // the app (`~/scratch/api` running `python server.py`).
    if is_interpreter(runtime)
        && let Some(c) = cwd
        && home.is_some_and(|h| home_place(c, h))
    {
        return Some(c.to_path_buf());
    }
    None
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const HOME: &str = "/Users/dev";

    /// A file system holding these paths (and their parents).
    fn fs(paths: &[&str]) -> impl Fn(&Path) -> bool + use<> {
        let mut set = BTreeSet::new();
        for p in paths {
            for a in Path::new(p).ancestors() {
                set.insert(a.to_path_buf());
            }
        }
        move |p: &Path| set.contains(p)
    }

    fn classify(
        name: &str,
        command: &str,
        exe: Option<&str>,
        cwd: Option<&str>,
        exists: &dyn Fn(&Path) -> bool,
    ) -> AppInfo {
        AppInfo::classify(
            &ProcessFacts {
                name,
                command,
                exe,
                cwd,
                home: Some(HOME),
            },
            exists,
        )
    }

    #[test]
    fn scratch_projects_outside_home_and_probed_binaries() {
        // A server in a scratch folder (outside the home folder) is a
        // project; installed places are not.
        let tmp = fs(&[
            "/private/tmp/demo/pyproject.toml",
            "/opt/acme/pyproject.toml",
        ]);
        let a = classify(
            "python3.13",
            "/usr/bin/python3 server.py",
            Some("/usr/bin/python3"),
            Some("/private/tmp/demo"),
            &tmp,
        );
        assert_eq!(
            (a.category, a.title.as_str(), a.runtime),
            (AppCategory::Project, "demo", AppRuntime::Python)
        );
        let b = classify(
            "python3.13",
            "/usr/bin/python3 server.py",
            Some("/usr/bin/python3"),
            Some("/opt/acme"),
            &tmp,
        );
        assert_ne!(b.category, AppCategory::Project);
        // A compiled program the path does not place: the probe decides,
        // for projects and tools only.
        let probe = |p: &Path| (p == Path::new("/usr/local/bin/api")).then_some(AppRuntime::Go);
        let facts = ProcessFacts {
            name: "api",
            command: "/usr/local/bin/api serve",
            exe: Some("/usr/local/bin/api"),
            cwd: Some("/Users/dev/src/shop"),
            home: Some(HOME),
        };
        let shop = fs(&["/Users/dev/src/shop/.git"]);
        assert_eq!(
            AppInfo::classify_with(&facts, &shop, &probe).runtime,
            AppRuntime::Go
        );
        assert_eq!(AppInfo::classify(&facts, &shop).runtime, AppRuntime::Native);
        let sys = ProcessFacts {
            name: "rapportd",
            command: "/usr/libexec/rapportd",
            exe: Some("/usr/libexec/rapportd"),
            ..facts
        };
        let never = |_: &Path| -> Option<AppRuntime> { panic!("system programs are not probed") };
        assert_eq!(
            AppInfo::classify_with(&sys, &shop, &never).category,
            AppCategory::System
        );
    }

    fn machine() -> impl Fn(&Path) -> bool {
        fs(&[
            "/Users/dev/source/python/apiserver/pyproject.toml",
            "/Users/dev/source/python/apiserver/.venv/bin/python3",
            "/Users/dev/source/python/apiserver/server.py",
            "/Users/dev/source/poc/signalsreport/Cargo.toml",
            "/Users/dev/source/poc/signalsreport/.git",
            "/Users/dev/source/poc/stocks/Cargo.toml",
            "/Users/dev/source/rust/earwig/.git",
            "/Users/dev/source/rust/earwig/crates/earwig-core/Cargo.toml",
            "/Users/dev/shop/web/package.json",
            "/Users/dev/shop/web/node_modules/.bin/vite",
            "/Users/dev/shop/web/node_modules/next/dist/bin/next",
        ])
    }

    #[test]
    fn apiserver_venv_python_is_your_project() {
        let a = classify(
            "python3.13",
            "/Users/dev/source/python/apiserver/.venv/bin/python3 server.py",
            Some(
                "/opt/homebrew/Cellar/python@3.13/3.13.5/Frameworks/Python.framework/Versions/3.13/Resources/Python.app/Contents/MacOS/Python",
            ),
            Some("/Users/dev/source/python/apiserver"),
            &machine(),
        );
        assert_eq!(a.category, AppCategory::Project);
        assert_eq!(a.title, "apiserver");
        assert_eq!(a.project.as_deref(), Some("apiserver"));
        assert_eq!(a.runtime, AppRuntime::Python);
        assert_eq!(a.label, "server.py");
        assert_eq!(
            a.project_root.as_deref(),
            Some("/Users/dev/source/python/apiserver")
        );
    }

    #[test]
    fn apiserver_without_cwd_uses_the_venv_path() {
        let a = classify(
            "python3.13",
            "/Users/dev/source/python/apiserver/.venv/bin/python3 server.py",
            None,
            None,
            &machine(),
        );
        assert_eq!(a.category, AppCategory::Project);
        assert_eq!(a.title, "apiserver");
    }

    #[test]
    fn rust_binaries_under_target_are_their_projects() {
        let a = classify(
            "signals-portal",
            "/Users/dev/source/poc/signalsreport/target/release/signals-portal",
            Some("/Users/dev/source/poc/signalsreport/target/release/signals-portal"),
            Some("/"),
            &machine(),
        );
        assert_eq!(a.category, AppCategory::Project);
        assert_eq!(a.title, "signalsreport");
        assert_eq!(a.runtime, AppRuntime::Rust);
        assert_eq!(a.label, "signals-portal");
        // Relative command line, absolute executable path.
        let s = classify(
            "stock-portal",
            "./target/release/stock-portal",
            Some("/Users/dev/source/poc/stocks/target/release/stock-portal"),
            Some("/Users/dev/source/poc/stocks"),
            &machine(),
        );
        assert_eq!(s.category, AppCategory::Project);
        assert_eq!(s.title, "stocks");
        assert_eq!(s.runtime, AppRuntime::Rust);
        assert_eq!(s.label, "stock-portal");
        // Even with no executable path, the relative command and the cwd
        // find it.
        let s = classify(
            "stock-portal",
            "./target/release/stock-portal",
            None,
            Some("/Users/dev/source/poc/stocks"),
            &machine(),
        );
        assert_eq!(
            (s.category, s.title.as_str()),
            (AppCategory::Project, "stocks")
        );
    }

    #[test]
    fn tools_and_services() {
        let fs = machine();
        let ollama = classify(
            "ollama",
            "/opt/homebrew/opt/ollama/bin/ollama serve",
            Some("/opt/homebrew/Cellar/ollama/0.13.0/bin/ollama"),
            Some("/"),
            &fs,
        );
        assert_eq!(ollama.category, AppCategory::Tool);
        assert_eq!(ollama.title, "ollama");
        assert_eq!(ollama.label, "ollama serve");
        let gv = classify(
            "gvproxy",
            "/opt/homebrew/Cellar/podman/6.1.4/libexec/podman/gvproxy -mtu 1500 -ssh-port 59401 -listen-vfkit unixgram:///var/folders/fq/T/podman/podman-machine-default-gvproxy.sock -forward-sock /Users/dev/.local/share/containers/podman/machine/podman.sock",
            Some("/opt/homebrew/Cellar/podman/6.1.4/libexec/podman/gvproxy"),
            Some("/"),
            &fs,
        );
        assert_eq!(
            (gv.category, gv.title.as_str(), gv.label.as_str()),
            (AppCategory::Tool, "gvproxy", "")
        );
        let vf = classify(
            "vfkit",
            "/opt/homebrew/Cellar/podman/6.1.4/libexec/podman/vfkit --cpus 4 --memory 8192 --bootloader efi,variable-store=/Users/dev/.local/share/containers/podman/machine/applehv/efi-bl",
            Some("/opt/homebrew/Cellar/podman/6.1.4/libexec/podman/vfkit"),
            None,
            &fs,
        );
        assert_eq!(vf.category, AppCategory::Tool);
        // An AI CLI working in a project is still a tool, and says where.
        let claude = classify(
            "claude",
            "claude",
            Some("/Users/dev/.local/share/claude/versions/2.1.3"),
            Some("/Users/dev/source/rust/earwig"),
            &fs,
        );
        assert_eq!(claude.category, AppCategory::Tool);
        assert_eq!(claude.title, "claude");
        assert_eq!(claude.project.as_deref(), Some("earwig"));
        // Its runtime is not the project's language, also when its
        // executable is not known (replaced by an update).
        assert_eq!(claude.runtime, AppRuntime::Native);
        let claude = classify(
            "claude",
            "claude",
            None,
            Some("/Users/dev/source/poc/signalsreport"),
            &fs,
        );
        assert_eq!(
            (claude.category, claude.runtime, claude.project.as_deref()),
            (AppCategory::Tool, AppRuntime::Native, Some("signalsreport"))
        );
        // A server in a hidden directory of home is an installed tool.
        let aalpaca = classify(
            "aalpaca",
            "/Users/dev/.aalpaca/bin/aalpaca serve",
            Some("/Users/dev/.aalpaca/bin/aalpaca"),
            Some("/"),
            &fs,
        );
        assert_eq!(
            (aalpaca.category, aalpaca.label.as_str()),
            (AppCategory::Tool, "aalpaca serve")
        );
        let podman_desktop = classify(
            "Podman Desktop",
            "/Applications/Podman Desktop.app/Contents/MacOS/Podman Desktop",
            Some("/Applications/Podman Desktop.app/Contents/MacOS/Podman Desktop"),
            Some("/"),
            &fs,
        );
        assert_eq!(
            (podman_desktop.category, podman_desktop.title.as_str()),
            (AppCategory::Tool, "Podman Desktop")
        );
        let pg = classify(
            "postgres",
            "/opt/homebrew/opt/postgresql@16/bin/postgres -D /opt/homebrew/var/postgresql@16",
            None,
            None,
            &fs,
        );
        assert_eq!((pg.category, pg.label.as_str()), (AppCategory::Tool, ""));
    }

    #[test]
    fn apps_and_system() {
        let fs = machine();
        let drive = classify(
            "Google Drive",
            "/Applications/Google Drive.app/Contents/MacOS/Google Drive --auto_restart_count=1 --first_auto_restart_timestamp=1997680 --single_process",
            Some("/Applications/Google Drive.app/Contents/MacOS/Google Drive"),
            Some("/"),
            &fs,
        );
        assert_eq!(
            (drive.category, drive.title.as_str()),
            (AppCategory::App, "Google Drive")
        );
        assert_eq!(drive.label, "");
        // Without the executable path, the command line still names it.
        let drive = classify(
            "Google Drive",
            "/Applications/Google Drive.app/Contents/MacOS/Google Drive --single_process",
            None,
            None,
            &fs,
        );
        assert_eq!(
            (drive.category, drive.title.as_str()),
            (AppCategory::App, "Google Drive")
        );
        let cc = classify(
            "ControlCenter",
            "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter",
            Some("/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter"),
            None,
            &fs,
        );
        assert_eq!(
            (cc.category, cc.title.as_str()),
            (AppCategory::System, "ControlCenter")
        );
        // Another user's daemon: no command line, no path.
        let rapportd = classify("rapportd", "", None, None, &fs);
        assert_eq!(rapportd.category, AppCategory::System);
        let rapportd = classify("rapportd", "", Some("/usr/libexec/rapportd"), None, &fs);
        assert_eq!(rapportd.category, AppCategory::System);
    }

    #[test]
    fn labels_from_command_lines() {
        let fs = machine();
        let uv = classify(
            "python3.12",
            "python3.12 -m uvicorn shop.main:app --host 0.0.0.0 --port 8000 --reload",
            None,
            Some("/Users/dev/source/python/apiserver"),
            &fs,
        );
        assert_eq!(uv.label, "uvicorn shop.main:app");
        assert_eq!(uv.category, AppCategory::Project);
        let uv = classify(
            "python3.13",
            "/Users/dev/source/python/apiserver/.venv/bin/python3 /Users/dev/source/python/apiserver/.venv/bin/uvicorn app:app --reload",
            None,
            Some("/Users/dev/source/python/apiserver"),
            &fs,
        );
        assert_eq!(uv.label, "uvicorn app:app");
        let vite = classify(
            "node",
            "node /Users/dev/shop/web/node_modules/.bin/vite --port 5173",
            None,
            Some("/Users/dev/shop/web"),
            &fs,
        );
        assert_eq!(
            (
                vite.label.as_str(),
                vite.title.as_str(),
                vite.runtime,
                vite.category
            ),
            ("vite", "web", AppRuntime::Node, AppCategory::Project)
        );
        let next = classify(
            "node",
            "node /Users/dev/shop/web/node_modules/next/dist/bin/next dev",
            None,
            Some("/Users/dev/shop/web"),
            &fs,
        );
        assert_eq!(next.label, "next dev");
        let inspect = classify(
            "node",
            "node --inspect=127.0.0.1:9229 -r dotenv/config server.js",
            None,
            Some("/Users/dev/shop/web"),
            &fs,
        );
        assert_eq!(inspect.label, "server.js");
        let jar = classify(
            "java",
            "java -Xmx1g -jar build/app-all.jar",
            None,
            None,
            &fs,
        );
        assert_eq!(
            (jar.label.as_str(), jar.runtime),
            ("app-all.jar", AppRuntime::Java)
        );
        let long = classify(
            "python3",
            "python3 -m an_extremely_long_module_name_that_goes_on_and_on",
            None,
            None,
            &fs,
        );
        assert!(long.label.chars().count() <= LABEL_MAX && long.label.ends_with('\u{2026}'));
        // A globally installed node tool is a tool, wherever it runs.
        let global = classify(
            "node",
            "node /opt/homebrew/lib/node_modules/@anthropic-ai/claude-code/cli.js",
            None,
            Some("/Users/dev/source/rust/earwig"),
            &fs,
        );
        assert_eq!(
            (global.category, global.label.as_str()),
            (AppCategory::Tool, "claude-code")
        );
    }

    #[test]
    fn nearest_marker_wins_and_home_is_not_a_project() {
        let fs = machine();
        let a = classify(
            "my-server",
            "/Users/dev/source/rust/earwig/crates/earwig-core/my-server",
            Some("/Users/dev/source/rust/earwig/crates/earwig-core/my-server"),
            None,
            &fs,
        );
        assert_eq!(a.title, "earwig-core");
        // A server started from the home folder itself is no project.
        let home = classify(
            "python3",
            "python3 -m http.server",
            None,
            Some("/Users/dev"),
            &fs,
        );
        assert_eq!(home.category, AppCategory::Tool);
        assert_eq!(home.label, "http.server");
        // An unmarked directory in home running a script is the app.
        let scratch = classify(
            "python3",
            "python3 serve.py",
            None,
            Some("/Users/dev/scratch/api"),
            &fs,
        );
        assert_eq!(
            (scratch.category, scratch.title.as_str()),
            (AppCategory::Project, "api")
        );
    }

    /// Real directory trees, through the real file system.
    #[test]
    fn real_directory_tree() {
        let base = std::env::temp_dir().join(format!("earwig-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let proj = home.join("code/shop-api");
        std::fs::create_dir_all(proj.join("target/debug")).unwrap();
        std::fs::create_dir_all(proj.join("src")).unwrap();
        std::fs::write(proj.join("Cargo.toml"), "[package]\nname = \"shop-api\"\n").unwrap();
        let exe = proj.join("target/debug/shop-api");
        let exe_s = exe.to_string_lossy().into_owned();
        let a = AppInfo::classify(
            &ProcessFacts {
                name: "shop-api",
                command: "target/debug/shop-api --port 8080",
                exe: Some(&exe_s),
                cwd: Some(&proj.to_string_lossy()),
                home: Some(&home.to_string_lossy()),
            },
            &|p: &Path| p.exists(),
        );
        assert_eq!(a.category, AppCategory::Project);
        assert_eq!(a.title, "shop-api");
        assert_eq!(a.runtime, AppRuntime::Rust);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn category_names_round_trip() {
        for c in AppCategory::ALL {
            assert_eq!(AppCategory::parse(c.as_str()), Some(c));
            assert_eq!(
                serde_json::to_string(&c).unwrap(),
                format!("\"{}\"", c.as_str())
            );
        }
    }
}
