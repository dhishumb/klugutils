//! ermine-extras: an RPC script that adds `:prs` (your open pull requests, via `gh`),
//! `:term` (a terminal in the local clone of the GitHub repository on the page) and `:jump`
//! (one fuzzy picker over every tab, pane and bookmark). It ships inside the Ermine bundle
//! and Ermine starts it on first use (`extras.enabled`): the bundle carries its
//! `--manifest`, from which Ermine registers the commands and keys as placeholders, and
//! the first invocation starts the script with `--idle-exit SECONDS`, after which it exits
//! once no command has run for that long (`ermine_core::ondemand`). A build of your own
//! runs from `startup = ["~/.cargo/bin/ermine-extras"]` in `~/.ermine/config.toml`, or by
//! hand, and then stays. It binds `<Space>o`, `<Space>p` and `<Space>T`
//! (`DEFAULT_BINDINGS`) where those keys are free; the bindings go with it.
//!
//! The connection that registered the commands only serves `command.invoke`: each
//! invocation is answered at once and then runs on a thread with a connection of its own,
//! so `gh`, a clone or an open prompt never holds up the next invocation. What a command
//! has to say goes to the statusbar with `message.show`.

mod config;
mod fuzzy;
mod github;
mod repos;
mod term;

use config::Config;
use ermine_rpc::{Client, ClientError, Message, Request, Response};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const USAGE: &str = "usage: ermine-extras [--help | --version | --manifest] [--idle-exit SECONDS]

Connects to the running Ermine ($ERMINE_RPC_SOCKET, else the socket for $ERMINE_DIR) and
adds :prs, :term and :jump until the browser goes away, or with --idle-exit until no
command ran for SECONDS. --manifest prints the commands and default bindings as JSON (the
bundle carries it, so Ermine knows them before it starts the script). Configuration:
$ERMINE_DIR/extras.toml (default ~/.ermine/extras.toml). ERMINE_EXTRAS_DRY_RUN=1 shows the
clone, checkout and terminal commands instead of running them.";

/// Normal-mode keys the script binds while it runs, each only if nothing binds it yet
/// (`keys.bind` with `if_unbound`): a default binding, `config.toml`, `:bind` all win.
const DEFAULT_BINDINGS: &[(&str, &str)] = &[
    ("<Space>o", "jump"),
    ("<Space>p", "prs"),
    ("<Space>T", "term"),
];

/// What every invocation shares.
struct Ctx {
    config: Config,
    /// `extras.toml`, as messages name it (`~/...`).
    config_path: String,
    home: PathBuf,
    /// `$PATH` plus the usual install directories: a Dock-launched Ermine starts its
    /// scripts with a bare `$PATH`, where `gh` and `ply` are not.
    path: String,
    dry_run: bool,
    /// Local clones by repository, scanned once per session (again on a miss).
    clones: Mutex<Option<HashMap<repos::Key, PathBuf>>>,
}

/// Why a command stopped early: a dismissed prompt says nothing, an error is shown.
enum Stop {
    Cancelled,
    Error(String),
}

impl From<ClientError> for Stop {
    fn from(e: ClientError) -> Self {
        match e {
            ClientError::Rpc(e) if e.code == ermine_rpc::ERR_CANCELLED => Stop::Cancelled,
            e => Stop::Error(e.to_string()),
        }
    }
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Stop::Error(e)
    }
}

/// `Ok(Some(text))` is shown as information.
type Outcome = Result<Option<String>, Stop>;

fn search_path(home: &Path) -> String {
    let own = std::env::var("PATH").unwrap_or_default();
    let home = home.display();
    let extra = [
        "/opt/homebrew/bin".to_string(),
        "/usr/local/bin".to_string(),
        format!("{home}/.local/bin"),
        format!("{home}/.cargo/bin"),
        "/usr/bin".to_string(),
        "/bin".to_string(),
    ];
    let mut dirs: Vec<String> = Vec::new();
    for d in own.split(':').map(str::to_string).chain(extra) {
        if !d.is_empty() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    dirs.join(":")
}

impl Ctx {
    fn which(&self, name: &str) -> Option<PathBuf> {
        use std::os::unix::fs::PermissionsExt;
        self.path
            .split(':')
            .map(|d| Path::new(d).join(name))
            .find(|p| {
                p.metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })
    }

    fn command(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.env("PATH", &self.path).stdin(Stdio::null());
        c
    }

    /// Run to completion with captured output.
    fn output(&self, mut c: Command) -> Result<Output, String> {
        c.output()
            .map_err(|e| format!("{:?}: {e}", c.get_program()))
    }

    fn gh(&self) -> Result<PathBuf, String> {
        self.which("gh")
            .ok_or_else(|| gh_missing(&self.config.github.host, &self.config_path))
    }

    /// `gh` for `host`: `GH_HOST` selects the account for Enterprise hosts.
    fn gh_command(&self, gh: &Path, host: &str) -> Command {
        let mut c = self.command(gh);
        c.env("GH_HOST", host);
        c
    }

    /// What to tell the user after `gh` failed for `host`.
    fn gh_failure(&self, gh: &Path, host: &str, out: &Output) -> String {
        let logged_in = self
            .gh_command(gh, host)
            .args(["auth", "status", "--hostname", host])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !logged_in {
            return gh_logged_out(host, &self.config_path);
        }
        format!("gh failed: {}", last_line(&out.stderr))
    }

    fn find_clone(&self, k: &repos::Key) -> Option<PathBuf> {
        let mut cache = self.clones.lock().unwrap();
        let roots = self.config.roots(&self.home);
        if let Some(dir) = cache.get_or_insert_with(|| repos::scan(&roots)).get(k)
            && dir.is_dir()
        {
            return Some(dir.clone());
        }
        // Not found (or moved since): the clone may be new, look once more.
        let fresh = repos::scan(&roots);
        let found = fresh.get(k).cloned();
        *cache = Some(fresh);
        found
    }

    fn remember_clone(&self, k: repos::Key, dir: PathBuf) {
        if let Some(map) = self.clones.lock().unwrap().as_mut() {
            map.insert(k, dir);
        }
    }

    /// Start a program that outlives the command (a terminal window): no stdio, its own
    /// process group, reaped on a thread.
    fn spawn_detached(&self, argv: &[String]) -> Result<(), String> {
        use std::os::unix::process::CommandExt;
        let program = self
            .which(&argv[0])
            .unwrap_or_else(|| PathBuf::from(&argv[0]));
        let mut child = self
            .command(&program)
            .args(&argv[1..])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("{}: {e}", argv[0]))?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

/// How to install gh: the package manager the platform has.
const GH_INSTALL: &str = if cfg!(target_os = "macos") {
    "brew install gh"
} else {
    "your package manager's gh (github-cli on Arch)"
};

/// `:prs` without `gh`: how to install it and log in, and for GitHub Enterprise the
/// setting that names the host.
fn gh_missing(host: &str, config: &str) -> String {
    if host == "github.com" {
        format!(
            "prs needs the GitHub CLI: install it ({GH_INSTALL}), then run gh auth login in a \
             terminal. GitHub Enterprise: set github.host in {config}, then gh auth login \
             --hostname HOST"
        )
    } else {
        format!(
            "prs needs the GitHub CLI: install it ({GH_INSTALL}), then run gh auth login \
             --hostname {host} in a terminal (github.host in {config})"
        )
    }
}

/// `gh` is there but has no login for `host`.
fn gh_logged_out(host: &str, config: &str) -> String {
    if host == "github.com" {
        format!(
            "gh is not logged in to github.com: run gh auth login in a terminal. GitHub \
             Enterprise: set github.host in {config}, then gh auth login --hostname HOST"
        )
    } else {
        format!(
            "gh is not logged in to {host}: run gh auth login --hostname {host} in a terminal \
             (github.host in {config})"
        )
    }
}

/// `path` with the home directory written `~`.
fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

fn last_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("no output")
        .trim()
        .to_string()
}

fn flag(p: &Value, name: &str) -> bool {
    let flags = &p["flags"];
    flags[name].as_bool().unwrap_or(false) || flags[name.replace('-', "_")].as_bool() == Some(true)
}

fn show(c: &mut Client, level: &str, text: &str) {
    let _ = c.call("message.show", json!({"text": text, "level": level}));
}

fn yesno(c: &mut Client, title: &str, default: bool) -> Result<bool, Stop> {
    let v = c.call(
        "prompt.ask",
        json!({"kind": "yesno", "title": title, "default": default}),
    )?;
    Ok(v["answer"].as_bool().unwrap_or(false))
}

// --- :prs ----------------------------------------------------------------------------------

fn prs(ctx: &Ctx, c: &mut Client, p: &Value) -> Outcome {
    let gh = ctx.gh()?;
    let host = ctx.config.github.host.clone();
    let hosts = if flag(p, "all-hosts") {
        let out = ctx.output({
            let mut cmd = ctx.command(&gh);
            cmd.args(["auth", "status", "--json", "hosts"]);
            cmd
        })?;
        let hosts = github::parse_auth_hosts(&String::from_utf8_lossy(&out.stdout));
        if hosts.is_empty() { vec![host] } else { hosts }
    } else {
        vec![host]
    };
    let (filter, what) = if flag(p, "review") {
        ("--review-requested=@me", "waiting for your review")
    } else if flag(p, "author") {
        ("--author=@me", "opened by you")
    } else {
        ("--assignee=@me", "assigned to you")
    };
    let mut found: Vec<(String, github::Pr)> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for h in &hosts {
        let mut cmd = ctx.gh_command(&gh, h);
        cmd.args([
            "search",
            "prs",
            filter,
            "--state=open",
            "--limit=100",
            "--json=number,title,repository,url,updatedAt",
        ]);
        let out = ctx.output(cmd)?;
        if !out.status.success() {
            errors.push(ctx.gh_failure(&gh, h, &out));
            continue;
        }
        let list = github::parse_prs(&String::from_utf8_lossy(&out.stdout))?;
        found.extend(list.into_iter().map(|pr| (h.clone(), pr)));
    }
    if found.is_empty() {
        if !errors.is_empty() {
            return Err(Stop::Error(errors.join("; ")));
        }
        return Ok(Some(format!(
            "No open pull requests {what} on {}",
            hosts.join(", ")
        )));
    }
    for e in &errors {
        show(c, "error", e);
    }
    found.sort_by(|a, b| b.1.updated.cmp(&a.1.updated));
    let several_hosts = hosts.len() > 1;
    let items: Vec<String> = found
        .iter()
        .map(|(h, pr)| {
            let host = if several_hosts {
                format!("{h}/")
            } else {
                String::new()
            };
            format!("{host}{}#{} {}", pr.repo, pr.number, pr.title)
        })
        .collect();
    let answer = c.call(
        "prompt.ask",
        json!({"kind": "choice", "title": format!("Pull requests {what}"), "items": items}),
    )?;
    let Some(i) = answer["answer"].as_u64() else {
        return Ok(None);
    };
    let Some((_, pr)) = found.get(i as usize) else {
        return Ok(None);
    };
    if flag(p, "tab") {
        c.call("tab.open", json!({"url": pr.url}))?;
    } else {
        let mut params = json!({"url": pr.url, "position": "stack"});
        if let Some(tab) = p["tab"]["id"].as_u64() {
            params["tab"] = json!(tab);
        }
        c.call("pane.open", params)?;
    }
    Ok(None)
}

// --- :term ---------------------------------------------------------------------------------

fn term(ctx: &Ctx, c: &mut Client, p: &Value) -> Outcome {
    let url = match p["tab"]["url"].as_str() {
        Some(u) => u.to_string(),
        None => c.call("tab.current", json!({}))?["url"]
            .as_str()
            .unwrap_or("")
            .to_string(),
    };
    let host = ctx.config.github.host.clone();
    let r = github::parse_url(&url, &host)
        .ok_or_else(|| format!("term: not a GitHub repository page on {host}: {url}"))?;
    let slug = format!("{}/{}", r.owner, r.repo);
    let k = repos::key(&host, &r.owner, &r.repo);
    let dir = match ctx.find_clone(&k) {
        Some(dir) => dir,
        None => {
            let dest = ctx.config.clone_root(&ctx.home).join(&r.repo);
            if dest.exists() && !repos::is_clone_of(&dest, &k) {
                return Err(Stop::Error(format!(
                    "term: no clone of {slug} under {}, and {} is something else",
                    ctx.config.repos.roots.join(", "),
                    dest.display()
                )));
            }
            if !dest.exists() {
                let title = format!("No clone of {slug}. Clone it into {}?", dest.display());
                if !yesno(c, &title, true)? {
                    return Ok(None);
                }
                let gh = ctx.gh()?;
                let repo_arg = if host == "github.com" {
                    slug.clone()
                } else {
                    format!("{host}/{slug}")
                };
                if ctx.dry_run {
                    show(
                        c,
                        "info",
                        &format!(
                            "dry run: GH_HOST={host} {} repo clone {repo_arg} {}",
                            gh.display(),
                            dest.display()
                        ),
                    );
                } else {
                    show(c, "info", &format!("Cloning {slug}..."));
                    let mut cmd = ctx.gh_command(&gh, &host);
                    cmd.args(["repo", "clone", &repo_arg]).arg(&dest);
                    let out = ctx.output(cmd)?;
                    if !out.status.success() {
                        return Err(Stop::Error(format!(
                            "term: cloning {slug} failed: {}",
                            last_line(&out.stderr)
                        )));
                    }
                    ctx.remember_clone(k, dest.clone());
                }
            }
            dest
        }
    };
    if let Some(n) = r.pr {
        let title = format!("Check out pull request #{n} in {}?", dir.display());
        if yesno(c, &title, false)? {
            let gh = ctx.gh()?;
            if ctx.dry_run {
                show(
                    c,
                    "info",
                    &format!(
                        "dry run: (cd {}; GH_HOST={host} {} pr checkout {n})",
                        dir.display(),
                        gh.display()
                    ),
                );
            } else {
                let mut cmd = ctx.gh_command(&gh, &host);
                cmd.args(["pr", "checkout", &n.to_string()])
                    .current_dir(&dir);
                let out = ctx.output(cmd)?;
                if !out.status.success() {
                    return Err(Stop::Error(format!(
                        "term: gh pr checkout {n} failed: {}",
                        last_line(&out.stderr)
                    )));
                }
            }
        }
    }
    open_terminal(ctx, c, &dir, &r.repo)
}

fn plyterm_app(home: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    [
        PathBuf::from("/Applications/Plyterm.app"),
        home.join("Applications/Plyterm.app"),
    ]
    .into_iter()
    .find(|p| p.is_dir())
}

fn open_terminal(ctx: &Ctx, c: &mut Client, dir: &Path, repo: &str) -> Outcome {
    if let Some(command) = ctx.config.terminal_command() {
        let argv = term::custom_argv(command, dir)?;
        if ctx.dry_run {
            show(c, "info", &format!("dry run: terminal: {argv:?}"));
            return Ok(None);
        }
        ctx.spawn_detached(&argv)?;
        return Ok(Some(format!("Terminal in {}", dir.display())));
    }
    let ply = ctx.which("ply").ok_or_else(|| {
        "term: plyterm's ply not found; install plyterm or set terminal.command in extras.toml"
            .to_string()
    })?;
    let session = term::session_name(repo);
    let attach = term::ply_attach_argv(
        plyterm_app(&ctx.home).as_deref(),
        &ply.display().to_string(),
        &session,
    );
    let cd = term::cd_line(dir);
    if ctx.dry_run {
        show(
            c,
            "info",
            &format!(
                "dry run: terminal: {attach:?}, then (for a new session) {:?}",
                [&ply.display().to_string(), "send", &session, &cd]
            ),
        );
        return Ok(None);
    }
    let sessions = |ctx: &Ctx| -> Vec<String> {
        let mut cmd = ctx.command(&ply);
        cmd.arg("ls").stderr(Stdio::null());
        ctx.output(cmd)
            .map(|o| term::parse_ply_ls(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default()
    };
    let existed = sessions(ctx).contains(&session);
    ctx.spawn_detached(&attach)?;
    if existed {
        return Ok(Some(format!(
            "plyterm session {session} was already open: attached, its directory left as it was"
        )));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sessions(ctx).contains(&session) {
        if Instant::now() > deadline {
            return Err(Stop::Error(format!(
                "term: plyterm session {session} did not appear within 10 s"
            )));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let mut cmd = ctx.command(&ply);
    cmd.args(["send", &session, &cd]);
    let out = ctx.output(cmd)?;
    if !out.status.success() {
        return Err(Stop::Error(format!(
            "term: ply send failed: {}",
            last_line(&out.stderr)
        )));
    }
    Ok(Some(format!(
        "plyterm session {session} in {}",
        dir.display()
    )))
}

// --- :jump ---------------------------------------------------------------------------------

enum Target {
    Tab(u64),
    Pane(u64),
    Url(String),
}

struct Entry {
    text: String,
    desc: String,
    extra: String,
    target: Target,
}

/// Every tab and pane of every window (`tab.list`, active window first), then the
/// bookmarks. Labels: `t3` the third tab of the active window, `t3.2` its second pane,
/// `w2:t1` the first tab of the window with id 2 (another window), `b4` the fourth
/// bookmark.
fn jump_entries(tabs: &[Value], bookmarks: &[Value]) -> Vec<Entry> {
    let active = tabs.first().and_then(|t| t["window"].as_u64());
    let mut out = Vec::new();
    for t in tabs {
        let index = t["index"].as_u64().unwrap_or(0);
        let label = match t["window"].as_u64() {
            w if w == active => format!("t{index}"),
            w => format!("w{}:t{index}", w.unwrap_or(0)),
        };
        let panes = t["panes"].as_array().cloned().unwrap_or_default();
        let title = t["name"]
            .as_str()
            .or(t["title"].as_str())
            .unwrap_or("")
            .to_string();
        let desc = if panes.len() > 1 {
            format!("{title} ({} panes)", panes.len())
        } else {
            title
        };
        if let Some(id) = t["id"].as_u64() {
            out.push(Entry {
                text: label.clone(),
                desc,
                extra: t["url"].as_str().unwrap_or("").to_string(),
                target: Target::Tab(id),
            });
        }
        if panes.len() > 1 {
            for (i, pane) in panes.iter().enumerate() {
                let Some(id) = pane["id"].as_u64() else {
                    continue;
                };
                out.push(Entry {
                    text: format!("{label}.{}", i + 1),
                    desc: pane["name"]
                        .as_str()
                        .or(pane["title"].as_str())
                        .unwrap_or("")
                        .to_string(),
                    extra: pane["url"].as_str().unwrap_or("").to_string(),
                    target: Target::Pane(id),
                });
            }
        }
    }
    for (i, b) in bookmarks.iter().enumerate() {
        let Some(url) = b["url"].as_str() else {
            continue;
        };
        let title = b["title"].as_str().unwrap_or("");
        let folder = b["folder"].as_str().unwrap_or("");
        out.push(Entry {
            text: format!("b{}", i + 1),
            desc: if folder.is_empty() {
                title.to_string()
            } else {
                format!("{folder}/{title}")
            },
            extra: url.to_string(),
            target: Target::Url(url.to_string()),
        });
    }
    out
}

/// The entry `answer` names: the row picked in the panel (`index`), else an exact label,
/// else the best fuzzy match over label, title and URL.
fn resolve<'a>(entries: &'a [Entry], answer: &str, index: Option<usize>) -> Option<&'a Entry> {
    if let Some(e) = index.and_then(|i| entries.get(i)) {
        return Some(e);
    }
    let answer = answer.trim();
    if let Some(e) = entries.iter().find(|e| e.text == answer) {
        return Some(e);
    }
    let hay: Vec<String> = entries
        .iter()
        .map(|e| format!("{} {} {}", e.text, e.desc, e.extra))
        .collect();
    fuzzy::rank(answer, hay.iter().map(String::as_str))
        .first()
        .map(|&i| &entries[i])
}

fn jump(c: &mut Client, p: &Value) -> Outcome {
    let tabs = c.call("tab.list", json!({}))?;
    let bookmarks = c.call("bookmark.list", json!({})).unwrap_or_default();
    let entries = jump_entries(
        tabs.as_array().map_or(&[][..], |v| v),
        bookmarks.as_array().map_or(&[][..], |v| v),
    );
    let query: Vec<&str> = p["args"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let query = query.join(" ");
    let (answer, index) = if query.trim().is_empty() {
        let items: Vec<Value> = entries
            .iter()
            .map(|e| json!({"text": e.text, "desc": e.desc, "extra": e.extra}))
            .collect();
        let v = c.call(
            "prompt.ask",
            json!({"kind": "text", "title": "Jump to", "items": items}),
        )?;
        let answer = v["answer"].as_str().unwrap_or("").to_string();
        if answer.trim().is_empty() {
            return Ok(None);
        }
        (answer, v["index"].as_u64().map(|i| i as usize))
    } else {
        (query, None)
    };
    let Some(entry) = resolve(&entries, &answer, index) else {
        return Err(Stop::Error(format!("jump: nothing matches {answer}")));
    };
    match &entry.target {
        Target::Tab(id) => c.call("tab.focus", json!({"id": id}))?,
        Target::Pane(id) => c.call("pane.focus", json!({"pane": id}))?,
        Target::Url(url) => c.call("tab.open", json!({"url": url}))?,
    };
    Ok(None)
}

// --- serving -------------------------------------------------------------------------------

fn run(ctx: &Ctx, name: &str, p: &Value) {
    let mut c = match Client::connect() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ermine-extras: {name}: cannot connect: {e}");
            return;
        }
    };
    let outcome = match name {
        "prs" => prs(ctx, &mut c, p),
        "term" => term(ctx, &mut c, p),
        "jump" => jump(&mut c, p),
        other => Err(Stop::Error(format!("{other}: no handler"))),
    };
    match outcome {
        Ok(Some(text)) => show(&mut c, "info", &text),
        Ok(None) | Err(Stop::Cancelled) => {}
        Err(Stop::Error(e)) => show(&mut c, "error", &e),
    }
}

/// The `command.register` params of every command, in registration order.
fn commands() -> Vec<Value> {
    let flag = |name: &str, short: Option<&str>, desc: &str| {
        let mut a = json!({"name": name, "kind": "flag", "desc": desc});
        if let Some(s) = short {
            a["short"] = json!(s);
        }
        a
    };
    vec![
        json!({
            "name": "prs",
            "desc": "Pick one of your open pull requests (gh) and open it beside the page",
            "args": [
                flag("review", Some("r"), "Pull requests waiting for your review"),
                flag("author", Some("a"), "Pull requests you opened"),
                flag("all-hosts", None, "Every host gh is logged in to"),
                flag("tab", Some("t"), "Open in a new tab instead of a pane"),
            ],
        }),
        json!({
            "name": "term",
            "desc": "Open a terminal in the local clone of the GitHub repository on the page",
        }),
        json!({
            "name": "jump",
            "desc": "Jump to a tab, pane or bookmark, picked by fuzzy search",
            "args": [{"name": "query", "kind": "vararg",
                      "desc": "Jump straight to the best match"}],
        }),
    ]
}

/// `--manifest`: what `register` and `bind_defaults` send, for the bundle
/// (`ermine_core::ondemand::Manifest`).
fn manifest() -> Value {
    let bindings: Vec<Value> = DEFAULT_BINDINGS
        .iter()
        .map(|(key, command)| json!({"mode": "normal", "key": key, "command": command}))
        .collect();
    json!({"commands": commands(), "bindings": bindings})
}

fn register(client: &mut Client) -> Result<(), ClientError> {
    for params in commands() {
        client.call("command.register", params)?;
    }
    Ok(())
}

/// `DEFAULT_BINDINGS`, each only where the key is free. A key that cannot be bound is
/// reported and the rest still are.
fn bind_defaults(client: &mut Client) {
    for (key, command) in DEFAULT_BINDINGS {
        let params = json!({"key": key, "command": command, "if_unbound": true});
        if let Err(e) = client.call("keys.bind", params) {
            eprintln!("ermine-extras: binding {key} to {command}: {e}");
        }
    }
}

/// Invocations running and when the last one ended, for `--idle-exit`.
struct Activity {
    active: usize,
    last: Instant,
}

impl Activity {
    /// How long to wait before looking again; `None` once `idle` has passed with nothing
    /// running.
    fn due(&self, idle: Duration, now: Instant) -> Option<Duration> {
        if self.active > 0 {
            return Some(idle);
        }
        let left = idle.saturating_sub(now.saturating_duration_since(self.last));
        (!left.is_zero()).then_some(left)
    }
}

/// Exit once no command ran for `idle`. The decision is taken under the lock the serving
/// loop takes before it accepts an invocation, so an accepted invocation always runs; one
/// sent as the process goes is never answered, and Ermine sends it to the next one.
fn idle_watch(activity: Arc<Mutex<Activity>>, idle: Duration) {
    loop {
        let wait = {
            let a = activity.lock().unwrap();
            match a.due(idle, Instant::now()) {
                Some(wait) => wait,
                // Quietly: Ermine shows a script's stderr as errors.
                None => std::process::exit(0),
            }
        };
        std::thread::sleep(wait);
    }
}

fn main() {
    let mut idle_exit: Option<Duration> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{USAGE}");
                return;
            }
            "--version" | "-V" => {
                println!("ermine-extras {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--manifest" => {
                println!("{}", manifest());
                return;
            }
            "--idle-exit" => match args.next().and_then(|s| s.parse::<u64>().ok()) {
                Some(secs) if secs > 0 => idle_exit = Some(Duration::from_secs(secs)),
                _ => {
                    eprintln!("ermine-extras: --idle-exit takes seconds\n{USAGE}");
                    std::process::exit(2);
                }
            },
            other => {
                eprintln!("ermine-extras: unknown argument {other}\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let config_file = ermine_rpc::ermine_dir().join("extras.toml");
    let config = Config::load(&config_file).unwrap_or_else(|e| {
        // Started by Ermine, stderr lines show as errors.
        eprintln!("ermine-extras: {e} (using the defaults)");
        Config::default()
    });
    let ctx = Arc::new(Ctx {
        config,
        config_path: tilde(&config_file, &home),
        path: search_path(&home),
        home,
        dry_run: std::env::var("ERMINE_EXTRAS_DRY_RUN").is_ok_and(|v| !v.is_empty() && v != "0"),
        clones: Mutex::new(None),
    });
    let mut client = match Client::connect() {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "ermine-extras: cannot connect to {}: {e} (is Ermine running?)",
                ermine_rpc::socket_path().display()
            );
            std::process::exit(2);
        }
    };
    if let Err(e) = register(&mut client) {
        eprintln!("ermine-extras: {e}");
        std::process::exit(1);
    }
    bind_defaults(&mut client);
    let activity = Arc::new(Mutex::new(Activity {
        active: 0,
        last: Instant::now(),
    }));
    if let Some(idle) = idle_exit {
        let activity = activity.clone();
        std::thread::spawn(move || idle_watch(activity, idle));
    }
    // Serve invocations until the connection closes.
    while let Ok(msg) = client.next_message() {
        let Message::Request(Request {
            id: Some(id),
            method,
            params,
            ..
        }) = msg
        else {
            continue;
        };
        if method != "command.invoke" {
            continue;
        }
        activity.lock().unwrap().active += 1;
        if client
            .send(&Response::ok(id, json!({"messages": []})))
            .is_err()
        {
            break;
        }
        let p = params.unwrap_or(Value::Null);
        let name = p["name"].as_str().unwrap_or("").to_string();
        let ctx = ctx.clone();
        let activity = activity.clone();
        std::thread::spawn(move || {
            run(&ctx, &name, &p);
            let mut a = activity.lock().unwrap();
            a.active -= 1;
            a.last = Instant::now();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Vec<Value>, Vec<Value>) {
        let tabs = json!([
            {"index": 1, "id": 1, "window": 1, "url": "https://example.com/", "title": "Example",
             "name": null, "panes": [{"id": 11, "url": "https://example.com/", "title": "Example"}]},
            {"index": 2, "id": 2, "window": 1, "url": "https://github.com/o/r/pull/3",
             "title": "Fix it", "name": null, "panes": [
                {"id": 21, "url": "https://github.com/o/r/pull/3", "title": "Fix it", "name": null},
                {"id": 22, "url": "ermine://start", "title": "Start", "name": "notes"}]},
            {"index": 1, "id": 5, "window": 7, "url": "https://docs.rs/", "title": "Docs.rs",
             "name": "rust docs", "panes": [{"id": 51, "url": "https://docs.rs/", "title": "Docs.rs"}]}
        ]);
        let bookmarks = json!([
            {"url": "https://jira.example/", "title": "Board", "folder": "Work/Jira", "added": ""},
            {"url": "https://news.example/", "title": "News", "folder": "", "added": ""}
        ]);
        (
            tabs.as_array().unwrap().clone(),
            bookmarks.as_array().unwrap().clone(),
        )
    }

    #[test]
    fn entries_cover_tabs_panes_and_bookmarks() {
        let (tabs, bookmarks) = fixture();
        let e = jump_entries(&tabs, &bookmarks);
        let rows: Vec<(&str, &str)> = e
            .iter()
            .map(|e| (e.text.as_str(), e.desc.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("t1", "Example"),
                ("t2", "Fix it (2 panes)"),
                ("t2.1", "Fix it"),
                ("t2.2", "notes"),
                ("w7:t1", "rust docs"),
                ("b1", "Work/Jira/Board"),
                ("b2", "News"),
            ]
        );
        assert!(matches!(e[3].target, Target::Pane(22)));
        assert!(matches!(e[4].target, Target::Tab(5)));
        assert!(matches!(&e[5].target, Target::Url(u) if u == "https://jira.example/"));
    }

    #[test]
    fn answers_resolve() {
        let (tabs, bookmarks) = fixture();
        let e = jump_entries(&tabs, &bookmarks);
        let text =
            |answer: &str, index: Option<usize>| resolve(&e, answer, index).map(|e| e.text.clone());
        assert_eq!(text("whatever", Some(6)).as_deref(), Some("b2"));
        assert_eq!(text("t2.2", None).as_deref(), Some("t2.2"));
        assert_eq!(text("jira", None).as_deref(), Some("b1"));
        assert_eq!(text("work board", None).as_deref(), Some("b1"));
        assert_eq!(text("rustdocs", None).as_deref(), Some("w7:t1"));
        assert_eq!(text("zzzz", None), None);
    }

    #[test]
    fn gh_messages_say_what_to_run() {
        let m = gh_missing("github.com", "~/.ermine/extras.toml");
        assert!(m.contains(GH_INSTALL), "{m}");
        assert!(m.contains("gh auth login in a terminal"), "{m}");
        assert!(m.contains("github.host in ~/.ermine/extras.toml"), "{m}");
        let m = gh_missing("git.corp.example", "~/.ermine/extras.toml");
        assert!(
            m.contains("gh auth login --hostname git.corp.example"),
            "{m}"
        );
        let m = gh_logged_out("github.com", "/x/extras.toml");
        assert!(m.starts_with("gh is not logged in to github.com"), "{m}");
        assert!(m.contains("github.host in /x/extras.toml"), "{m}");
        let m = gh_logged_out("git.corp.example", "/x/extras.toml");
        assert!(
            m.contains("gh auth login --hostname git.corp.example"),
            "{m}"
        );
        assert_eq!(
            tilde(
                Path::new("/home/u/.ermine/extras.toml"),
                Path::new("/home/u")
            ),
            "~/.ermine/extras.toml"
        );
        assert_eq!(
            tilde(Path::new("/srv/e/extras.toml"), Path::new("/home/u")),
            "/srv/e/extras.toml"
        );
    }

    /// The default keys are distinct and free in Ermine's normal-mode defaults on both
    /// platforms: neither bound nor a prefix of a binding, nor bound as a prefix of them.
    #[test]
    fn default_bindings_are_free() {
        use ermine_core::keys::{KeySequence, SequenceMatch};
        let keys: std::collections::HashSet<&str> =
            DEFAULT_BINDINGS.iter().map(|(k, _)| *k).collect();
        assert_eq!(keys.len(), DEFAULT_BINDINGS.len());
        for mac in [true, false] {
            let defaults = ermine_core::defaults::default_bindings(mac);
            for (key, command) in DEFAULT_BINDINGS {
                assert!(["jump", "prs", "term"].contains(command));
                let ours = KeySequence::parse(key).unwrap();
                for (mode, k, c) in &defaults {
                    if *mode != "normal" {
                        continue;
                    }
                    let theirs = KeySequence::parse(k).unwrap();
                    assert_eq!(
                        ours.matches(&theirs),
                        SequenceMatch::NoMatch,
                        "{key} collides with {k} ({c})"
                    );
                    assert_eq!(
                        theirs.matches(&ours),
                        SequenceMatch::NoMatch,
                        "{k} ({c}) is a prefix of {key}"
                    );
                }
            }
        }
    }

    /// The manifest is what `register` and `bind_defaults` send, in the form Ermine reads.
    #[test]
    fn manifest_matches_registration() {
        let m = ermine_core::ondemand::Manifest::parse(&manifest().to_string()).unwrap();
        assert_eq!(m.names().collect::<Vec<_>>(), ["prs", "term", "jump"]);
        assert_eq!(m.commands.len(), commands().len());
        for (c, sent) in m.commands.iter().zip(commands()) {
            assert_eq!(&Value::Object(c.clone()), &sent);
        }
        let binds: Vec<(&str, &str)> = m
            .bindings
            .iter()
            .map(|b| (b.key.as_str(), b.command.as_str()))
            .collect();
        assert_eq!(binds, DEFAULT_BINDINGS);
        assert!(m.bindings.iter().all(|b| b.mode == "normal"));
    }

    #[test]
    fn idle_exit_waits_for_running_commands() {
        let idle = Duration::from_secs(10);
        let t0 = Instant::now();
        let mut a = Activity {
            active: 0,
            last: t0,
        };
        assert_eq!(a.due(idle, t0), Some(idle));
        assert_eq!(
            a.due(idle, t0 + Duration::from_secs(4)),
            Some(Duration::from_secs(6))
        );
        assert_eq!(a.due(idle, t0 + idle), None);
        a.active = 1;
        assert_eq!(a.due(idle, t0 + idle * 5), Some(idle));
    }

    #[test]
    fn path_has_install_dirs() {
        let p = search_path(Path::new("/home/u"));
        assert!(p.split(':').any(|d| d == "/home/u/.cargo/bin"));
        assert!(p.split(':').any(|d| d == "/opt/homebrew/bin"));
        let dirs: Vec<&str> = p.split(':').collect();
        let unique: std::collections::HashSet<&str> = dirs.iter().copied().collect();
        assert_eq!(dirs.len(), unique.len());
    }
}
