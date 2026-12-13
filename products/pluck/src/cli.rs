//! Command line: hand-rolled argument parsing (`parse`, pure) and the
//! client side of each subcommand (`run`), which talks to the daemon over
//! `ipc` and never touches the store files itself.

use std::fmt;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::ipc::{self, Request, Response, WireItem, WireKind};

/// `pluck --help`: one row per command (arguments after the command name,
/// then what it does; continuation lines start with an empty first column).
const USAGE_ROWS: &[(&str, &str)] = &[
    ("", "open the panel; with data piped in, copy it; with"),
    ("", "no daemon running, run the daemon"),
    ("settings", "open the Settings window (also: {app}.app)"),
    (
        "daemon",
        "run the daemon here: clipboard watcher, hotkeys, panel",
    ),
    (
        "daemon start|stop|restart",
        "through the LaunchAgent when it is installed",
    ),
    ("", "(stop unloads it so launchd does not restart it)"),
    (
        "daemon install|uninstall",
        "write and load / unload and remove the LaunchAgent",
    ),
    ("", "(launch at login, restart on crash)"),
    (
        "daemon status",
        "the LaunchAgent's state (installed, loaded, pid)",
    ),
    ("copy", "copy stdin as text"),
    ("copy --image", "copy stdin as a PNG image"),
    (
        "copy FILE...",
        "copy files (as file references, like Finder)",
    ),
    ("copy --image FILE.png", "copy the image in FILE.png"),
    (
        "paste [-n N]",
        "print item N (default 0, the newest): text as-is,",
    ),
    ("", "images as PNG bytes, files one path per line"),
    (
        "  --image",
        "the newest image (or check that item N is one)",
    ),
    ("  --clipboard", "put the item on the clipboard instead"),
    ("ls [-n N]", "list items (index, kind, age, preview)"),
    ("rm N", "remove item N"),
    ("pin N", "pin or unpin item N"),
    ("clear", "remove every unpinned item"),
    ("show", "open the panel"),
    ("note", "open the panel on a new note"),
    (
        "import-curl",
        "open the Import curl form (Kludge) on the clipboard's",
    ),
    ("", "newest curl command"),
    (
        "menu [--prompt TEXT]",
        "pick one of stdin's lines in the panel and print it",
    ),
    ("", "(exit 1 on esc); from a terminal: open the launcher"),
    (
        "keys [--json|--tsv] [WORDS]",
        "the panel's keys, as Ctrl+/ shows them; WORDS narrow",
    ),
    ("", "them (exit 1: nothing matches); --json: schema 1"),
    (
        "status",
        "is the daemon running? pid, uptime, counts, agent",
    ),
    (
        "migrate",
        "move Secret values still under the {legacy} keychain",
    ),
    ("", "service to {app}'s now (the installer runs this)"),
    (
        "doctor [--json]",
        "the store key (Keychain), modes, recovery seal, daemon",
    ),
    ("", "counts; never data or key material"),
    (
        "store export FILE [--json]",
        "write every data file and Secret value into FILE,",
    ),
    ("", "encrypted with a passphrase (asked twice; 12+ chars)"),
    (
        "store import FILE [--replace]",
        "bring an export in (daemon stopped); --replace keeps",
    ),
    ("", "the current store aside, encrypted"),
    (
        "store seal [--check]",
        "seal the store key to the recovery key (db-key.age)",
    ),
    (
        "store recover",
        "put the sealed key back into this Mac's Keychain with",
    ),
    ("", "the recovery key (daemon stopped)"),
    (
        "store unlock",
        "let this build read the store key (macOS asks once:",
    ),
    ("", "Always Allow); run it in a terminal after a rebuild"),
    (
        "store backup LABEL",
        "copy the data files, encrypted, to backup/LABEL/",
    ),
    ("", "(the installer's pre-<version>; the newest two kept)"),
    (
        "recovery create|rotate",
        "make the recovery key pair; prints the secret once",
    ),
    (
        "recovery status [--json]",
        "is each installed product sealed to the current key?",
    ),
    (
        "doctor kludge",
        "run Kludge's calls from the daemon and from here; prints",
    ),
    ("", "exit codes, times and stderr, never notes or code"),
    ("--version | --help", ""),
];

/// The usage text, with the names from `brand`.
pub fn usage() -> String {
    use crate::brand::{APP_NAME, CLI, DATA_DIR, HOME_ENV};
    let first = |args: &str| -> String {
        if args.starts_with("  --") {
            // An option of the command above, indented under it.
            format!("{}{args}", " ".repeat(CLI.len() + 1))
        } else if args.is_empty() {
            CLI.to_string()
        } else {
            format!("{CLI} {args}")
        }
    };
    let width = USAGE_ROWS
        .iter()
        .map(|(a, _)| first(a).chars().count())
        .max()
        .unwrap_or(0);
    let mut out = String::from("Usage:\n");
    for (i, (args, what)) in USAGE_ROWS.iter().enumerate() {
        // A row with no arguments after the first one continues the
        // description above it.
        let col = if args.is_empty() && i > 0 {
            String::new()
        } else {
            first(args)
        };
        let what = what
            .replace("{app}", APP_NAME)
            .replace("{legacy}", crate::brand::legacy::APP_NAME);
        let line = format!("  {col:<width$}  {what}");
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.push_str(&format!(
        "\nKinds: ¶ text  ▣ image  ▤ files. Data lives in ~/{DATA_DIR}/ (${HOME_ENV}).\n\
         Keybinds and settings: docs/USER_GUIDE.md."
    ));
    out
}

/// LaunchServices puts the launched app's bundle id here; a shell
/// inherits its terminal's id instead (decision 3).
pub const BUNDLE_ID_ENV: &str = "__CFBundleIdentifier";

/// Our bundle id (`scripts/bundle-app.sh` writes the same one).
pub const BUNDLE_ID: &str = crate::brand::BUNDLE_ID;

/// What stdin is, for the bare-`pluck` rule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stdin {
    /// A terminal, `/dev/null`, a socket: nothing to copy.
    #[default]
    Other,
    /// A pipe (FIFO) or a regular file: `echo hi | pluck` copies.
    Data,
}

/// The facts the bare-`pluck` rule depends on, injected so `role` is
/// pure (`Launch::detect` reads them from the process).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    /// `$__CFBundleIdentifier`.
    pub bundle_id: Option<String>,
    pub stdin: Stdin,
    /// The daemon's socket exists.
    pub daemon_socket: bool,
}

impl Launch {
    pub fn detect() -> Launch {
        Launch {
            bundle_id: std::env::var(BUNDLE_ID_ENV).ok(),
            stdin: if stdin_is_data() {
                Stdin::Data
            } else {
                Stdin::Other
            },
            daemon_socket: socket_exists(),
        }
    }
}

/// What a `pluck` with no command does (decision 3):
/// 1. launched by LaunchServices (Finder, Spotlight, Dock: our bundle id
///    in `__CFBundleIdentifier`, or a `-psn_…` argument) → Settings;
/// 2. data on stdin → copy it (the xclip habit);
/// 3. a daemon socket exists → show the panel;
/// 4. otherwise → run the daemon, so a bare `pluck` on a fresh machine
///    still works.
///
/// The LaunchAgent always passes `daemon` explicitly. Pure.
pub fn role(args: &[String], launch: &Launch) -> Command {
    let by_launch_services = args.iter().any(|a| a.starts_with("-psn_"))
        || launch.bundle_id.as_deref() == Some(BUNDLE_ID);
    if by_launch_services {
        Command::Settings
    } else if launch.stdin == Stdin::Data {
        Command::Copy(CopySource::StdinText)
    } else if launch.daemon_socket {
        Command::Show
    } else {
        Command::Daemon
    }
}

/// `args` names no command (only LaunchServices' `-psn_…`, or nothing).
pub fn is_bare(args: &[String]) -> bool {
    args.iter().all(|a| a.starts_with("-psn_"))
}

/// `pluck daemon <action>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentCmd {
    Start,
    Stop,
    Restart,
    Install,
    Uninstall,
    Status,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Run the daemon in this process.
    Daemon,
    /// Control the daemon / its LaunchAgent.
    Agent(AgentCmd),
    /// The Settings window (its own process).
    Settings,
    Copy(CopySource),
    Paste {
        index: Option<usize>,
        image: bool,
        clipboard: bool,
    },
    Ls {
        limit: Option<usize>,
    },
    Rm {
        index: usize,
    },
    Pin {
        index: usize,
    },
    Clear,
    Show,
    /// `pluck note`: the note editor on a blank note.
    Note,
    /// `pluck import-curl`: the Import curl form.
    ImportCurl,
    /// `pluck menu`: dmenu over the panel (piped stdin), or the launcher.
    Menu {
        prompt: Option<String>,
    },
    Status,
    /// `store::migrate_secrets` in the daemon.
    Migrate,
    /// `pluck doctor kludge` (3.11.1): Kludge's calls from the daemon and
    /// from this terminal, side by side, to send.
    DoctorKludge,
    /// `pluck doctor [--json]` (3.17.0; `--json` 3.17.1).
    Doctor {
        json: bool,
    },
    /// `pluck store …` (3.17.0).
    Store(crate::storecli::StoreCmd),
    /// `pluck recovery …` (3.17.0).
    Recovery(crate::storecli::RecoveryCmd),
    /// `pluck keys [--json|--tsv] [query]` (3.51.0): the panel's key
    /// table, as the help shows it (`keys::help`), narrowed by the query.
    Keys {
        format: KeysFormat,
        query: String,
    },
    Version,
    Help,
}

/// How `pluck keys` prints the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeysFormat {
    /// The help's plain-text picture (`Help::render`).
    Text,
    /// The shared schema 1 (`Help::to_json`).
    Json,
    /// `keys what topic section`, tab-separated (`Help::to_tsv`).
    Tsv,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopySource {
    StdinText,
    StdinImage,
    Files(Vec<PathBuf>),
    ImageFile(PathBuf),
}

/// A command line we can't run; `main` prints it with the usage text and
/// exits with status 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageError(pub String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub const USAGE_EXIT: i32 = 2;

fn err<T>(msg: impl Into<String>) -> Result<T, UsageError> {
    Err(UsageError(msg.into()))
}

fn number(what: &str, s: Option<&String>) -> Result<usize, UsageError> {
    match s {
        None => err(format!("{what} needs a number")),
        Some(s) => s
            .parse()
            .map_err(|_| UsageError(format!("{what}: {s:?} is not a number"))),
    }
}

/// Parse the arguments after the program name. A bare `pluck` (no
/// command; LaunchServices' `-psn_…` argument does not count) is decided
/// by `role` from `launch`.
pub fn parse(args: &[String], launch: &Launch) -> Result<Command, UsageError> {
    if is_bare(args) {
        return Ok(role(args, launch));
    }
    let args: Vec<&String> = args.iter().filter(|a| !a.starts_with("-psn_")).collect();
    let Some((first, rest)) = args.split_first() else {
        return Ok(role(&[], launch));
    };
    let no_args = |cmd: Command| -> Result<Command, UsageError> {
        match rest.first() {
            None => Ok(cmd),
            Some(a) => err(format!("{first}: unexpected argument {a:?}")),
        }
    };
    match first.as_str() {
        "--version" | "-V" => no_args(Command::Version),
        "--help" | "-h" | "help" => no_args(Command::Help),
        "settings" => no_args(Command::Settings),
        "daemon" => {
            let Some((action, extra)) = rest.split_first() else {
                return Ok(Command::Daemon);
            };
            if let Some(a) = extra.first() {
                return err(format!("daemon {action}: unexpected argument {a:?}"));
            }
            Ok(Command::Agent(match action.as_str() {
                "start" => AgentCmd::Start,
                "stop" => AgentCmd::Stop,
                "restart" => AgentCmd::Restart,
                "install" => AgentCmd::Install,
                "uninstall" => AgentCmd::Uninstall,
                "status" => AgentCmd::Status,
                other => return err(format!("daemon: unknown action {other:?}")),
            }))
        }
        "keys" => {
            let mut format = KeysFormat::Text;
            let mut words: Vec<&str> = Vec::new();
            for a in rest {
                match a.as_str() {
                    "--json" if format == KeysFormat::Text => format = KeysFormat::Json,
                    "--tsv" if format == KeysFormat::Text => format = KeysFormat::Tsv,
                    "--json" | "--tsv" => return err("keys: one of --json and --tsv"),
                    f if f.starts_with("--") => return err(format!("keys: unknown option {f}")),
                    w => words.push(w),
                }
            }
            Ok(Command::Keys {
                format,
                query: words.join(" "),
            })
        }
        "clear" => no_args(Command::Clear),
        "show" => no_args(Command::Show),
        "note" => no_args(Command::Note),
        "import-curl" => no_args(Command::ImportCurl),
        "status" => no_args(Command::Status),
        "migrate" => no_args(Command::Migrate),
        "doctor" => match rest {
            [] => Ok(Command::Doctor { json: false }),
            [w] if *w == "--json" => Ok(Command::Doctor { json: true }),
            [w] if *w == "kludge" => Ok(Command::DoctorKludge),
            _ => err("doctor: `pluck doctor [--json]` or `pluck doctor kludge`"),
        },
        "store" => parse_store(rest).map(Command::Store),
        "recovery" => {
            use crate::storecli::RecoveryCmd;
            let json = rest.iter().skip(1).any(|a| *a == "--json");
            let extra = rest
                .iter()
                .skip(1)
                .find(|a| a.as_str() != "--json" || rest.first().is_none_or(|v| *v != "status"));
            if let Some(a) = extra {
                return err(format!("recovery: unexpected argument {a:?}"));
            }
            Ok(Command::Recovery(match rest.first().map(|s| s.as_str()) {
                Some("create") => RecoveryCmd::Create,
                Some("rotate") => RecoveryCmd::Rotate,
                Some("status") => RecoveryCmd::Status { json },
                Some(other) => return err(format!("recovery: unknown action {other:?}")),
                None => return err("recovery: create, rotate or status"),
            }))
        }
        "menu" => {
            let mut prompt = None;
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--prompt" | "-p" => match it.next() {
                        Some(p) => prompt = Some(p.to_string()),
                        None => return err("menu --prompt needs a text"),
                    },
                    other => return err(format!("menu: unexpected argument {other:?}")),
                }
            }
            Ok(Command::Menu { prompt })
        }
        "copy" => {
            let mut image = false;
            let mut files = Vec::new();
            let mut flags_done = false;
            for a in rest {
                match a.as_str() {
                    "--" if !flags_done => flags_done = true,
                    "--image" | "-i" if !flags_done => image = true,
                    f if !flags_done && f.starts_with('-') && f != "-" => {
                        return err(format!("copy: unknown option {f:?}"));
                    }
                    _ => files.push(PathBuf::from(a.as_str())),
                }
            }
            Ok(Command::Copy(match (image, files.len()) {
                (false, 0) => CopySource::StdinText,
                (true, 0) => CopySource::StdinImage,
                (true, 1) => CopySource::ImageFile(files.remove(0)),
                (true, _) => return err("copy --image takes one file"),
                (false, _) => CopySource::Files(files),
            }))
        }
        "paste" => {
            let (mut index, mut image, mut clipboard) = (None, false, false);
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-n" => index = Some(number("paste -n", it.next().copied())?),
                    "--image" | "-i" => image = true,
                    "--clipboard" | "-c" => clipboard = true,
                    other => return err(format!("paste: unknown argument {other:?}")),
                }
            }
            Ok(Command::Paste {
                index,
                image,
                clipboard,
            })
        }
        "ls" | "list" => {
            let mut limit = None;
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-n" => limit = Some(number("ls -n", it.next().copied())?),
                    other => return err(format!("ls: unknown argument {other:?}")),
                }
            }
            Ok(Command::Ls { limit })
        }
        "rm" | "pin" => {
            if rest.len() != 1 {
                return err(format!("{first} takes exactly one item number"));
            }
            let index = number(first, rest.first().copied())?;
            Ok(if first.as_str() == "rm" {
                Command::Rm { index }
            } else {
                Command::Pin { index }
            })
        }
        other if other.starts_with('-') => err(format!("unknown option {other:?}")),
        other => err(format!("unknown command {other:?}")),
    }
}

/// `pluck store <verb> …`. A passphrase or a recovery key is never an
/// argument: they are read from the terminal or stdin.
fn parse_store(rest: &[&String]) -> Result<crate::storecli::StoreCmd, UsageError> {
    use crate::storecli::StoreCmd;
    let Some((verb, args)) = rest.split_first() else {
        return err("store: export, import, seal, recover, unlock or backup");
    };
    let mut file: Option<PathBuf> = None;
    let (mut json, mut replace, mut check) = (false, false, false);
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            "--replace" if verb.as_str() == "import" => replace = true,
            "--check" if verb.as_str() == "seal" => check = true,
            f if f.starts_with('-') => return err(format!("store {verb}: unknown option {f:?}")),
            f if file.is_none() && matches!(verb.as_str(), "export" | "import" | "backup") => {
                file = Some(PathBuf::from(f))
            }
            other => return err(format!("store {verb}: unexpected argument {other:?}")),
        }
    }
    let need_file = || {
        file.clone()
            .ok_or_else(|| UsageError(format!("store {verb} needs a FILE")))
    };
    Ok(match verb.as_str() {
        "export" => StoreCmd::Export {
            file: need_file()?,
            json,
        },
        "import" => StoreCmd::Import {
            file: need_file()?,
            replace,
            json,
        },
        "seal" => StoreCmd::Seal { check, json },
        "recover" => StoreCmd::Recover { json },
        "unlock" => StoreCmd::Unlock { json },
        "backup" => StoreCmd::Backup {
            label: file
                .clone()
                .ok_or_else(|| UsageError("store backup needs a LABEL (pre-<version>)".into()))?
                .to_string_lossy()
                .into_owned(),
            json,
        },
        "forget-keychain" if !json => StoreCmd::ForgetKeychain,
        other => return err(format!("store: unknown action {other:?}")),
    })
}

/// True when stdin is a pipe or a regular file (not a terminal, not
/// /dev/null): `echo hi | pluck` means copy.
#[cfg(unix)]
pub fn stdin_is_data() -> bool {
    use std::os::fd::AsFd;
    use std::os::unix::fs::FileTypeExt;
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return false;
    }
    let Ok(fd) = stdin.as_fd().try_clone_to_owned() else {
        return false;
    };
    std::fs::File::from(fd).metadata().is_ok_and(|m| {
        let ft = m.file_type();
        ft.is_fifo() || ft.is_file()
    })
}

#[cfg(not(unix))]
pub fn stdin_is_data() -> bool {
    false
}

/// The daemon's socket file exists (it may be stale after a `kill -9`;
/// `main` falls back to running the daemon when `show` finds nobody).
#[cfg(unix)]
fn socket_exists() -> bool {
    use std::os::unix::fs::FileTypeExt;
    ipc::socket_path()
        .and_then(|p| std::fs::symlink_metadata(p).ok())
        .is_some_and(|m| m.file_type().is_socket())
}

#[cfg(not(unix))]
fn socket_exists() -> bool {
    false
}

/// Run a client command; returns the process exit status.
pub fn run(cmd: Command) -> i32 {
    let result = match cmd {
        Command::Version => {
            println!("{} {}", crate::brand::CLI, env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Help => {
            println!("{}", usage());
            Ok(())
        }
        Command::Daemon | Command::Settings => Err("internal: not a client command".into()),
        Command::Agent(a) => agent(a),
        Command::Copy(src) => copy(src),
        Command::Paste {
            index,
            image,
            clipboard,
        } => paste(index, image, clipboard),
        Command::Ls { limit } => ls(limit),
        Command::Rm { index } => expect_ok(Request::Remove { index }),
        Command::Pin { index } => match ipc::request(&Request::Pin { index }) {
            Ok(Response::Item(it)) => {
                println!(
                    "{} {}",
                    if it.pinned { "pinned" } else { "unpinned" },
                    it.index
                );
                Ok(())
            }
            other => Err(failure(other)),
        },
        Command::Clear => expect_ok(Request::Clear),
        Command::Show => expect_ok(Request::Show),
        Command::Note => expect_ok(Request::NewNote),
        Command::ImportCurl => expect_ok(Request::ImportCurl),
        Command::Menu { prompt } => return menu(prompt),
        Command::Status => status(),
        Command::DoctorKludge => {
            doctor_kludge();
            Ok(())
        }
        Command::Doctor { json } => return crate::storecli::doctor(json),
        Command::Keys { format, query } => {
            let (out, code) = keys_output(&crate::config::peek(), format, &query);
            print!("{out}");
            return code;
        }
        Command::Store(c) => return crate::storecli::run_store(c),
        Command::Recovery(c) => return crate::storecli::run_recovery(c),
        Command::Migrate => match migrate() {
            Ok(Response::Secrets { moved, remaining }) => {
                println!("moved {moved}");
                println!("remaining {remaining}");
                Ok(())
            }
            other => Err(failure(other)),
        },
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            say!("{e}");
            1
        }
    }
}

/// `pluck keys` (3.51.0): the help's rows matching `query` (every word,
/// any case; `klug_help::Help::filter`), as `format` says, and the exit
/// code: 0, or 1 when a query matched nothing (JSON and TSV still print
/// their empty table). Reads only the config (the hotkeys it sets); no
/// daemon, no store.
pub fn keys_output(cfg: &crate::config::Config, format: KeysFormat, query: &str) -> (String, i32) {
    let help = crate::keys::help(cfg).filter(query);
    let empty = help.is_empty() && !query.trim().is_empty();
    let out = match format {
        KeysFormat::Json => format!("{}\n", help.to_json(crate::brand::CLI)),
        KeysFormat::Tsv => help.to_tsv(),
        KeysFormat::Text if empty => String::new(),
        // Whole lines: a terminal wraps them, nothing is cut.
        KeysFormat::Text => help.render(usize::MAX),
    };
    if empty {
        say!("keys: nothing matches `{}`", query.trim());
    }
    (out, i32::from(empty))
}

/// `MigrateSecrets`, waiting long enough for someone to answer the
/// Keychain prompts each move can raise (the default wait is 30 s).
fn migrate() -> Result<Response, String> {
    say!(
        "moving Secret values from the {:?} to the {:?} keychain service; \
         answer any Keychain prompt with Always Allow",
        crate::brand::legacy::KEYCHAIN_SERVICE,
        crate::brand::KEYCHAIN_SERVICE
    );
    ipc::request_timeout(&Request::MigrateSecrets, Some(MIGRATE_TIMEOUT))
}

/// `pluck menu`'s exit status when anything goes wrong (0 is a pick, 1
/// a cancel, as dmenu does).
pub const MENU_ERROR: i32 = 2;

/// `pluck menu`. From a terminal: open the launcher. With stdin piped:
/// show its lines, print the one picked (exit 0) or nothing on Esc (exit
/// 1); any failure exits 2.
fn menu(prompt: Option<String>) -> i32 {
    if std::io::stdin().is_terminal() {
        return match expect_ok(Request::ShowMenu) {
            Ok(()) => 0,
            Err(e) => {
                say!("{e}");
                MENU_ERROR
            }
        };
    }
    match menu_pick(prompt) {
        Ok(Some(line)) => {
            let mut out = std::io::stdout().lock();
            match writeln!(out, "{line}").and_then(|()| out.flush()) {
                Ok(()) => 0,
                Err(e) => {
                    say!("write stdout: {e}");
                    MENU_ERROR
                }
            }
        }
        Ok(None) => 1,
        Err(e) => {
            say!("{e}");
            MENU_ERROR
        }
    }
}

fn menu_pick(prompt: Option<String>) -> Result<Option<String>, String> {
    let text = String::from_utf8(read_stdin()?).map_err(|_| "stdin is not UTF-8 text")?;
    let lines = menu_lines(&text);
    if lines.is_empty() {
        return Err("nothing to pick from (stdin was empty)".into());
    }
    let n = lines.len();
    let req = Request::Menu { lines, prompt };
    // The daemon drops a request past its size cap mid-read; say why here.
    let size = serde_json::to_vec(&req).map_or(0, |v| v.len() as u64 + 1);
    let cap = ipc::request_cap(&crate::config::peek());
    if size >= cap {
        return Err(format!(
            "too much input for one menu: {n} lines make a {size}-byte request; \
             the daemon accepts at most {cap} bytes (max_image_bytes in config.json sets it)"
        ));
    }
    // No read timeout: a person may take minutes to pick.
    match ipc::request_timeout(&req, None) {
        Ok(Response::Pick(line)) => Ok(Some(line)),
        Ok(Response::Cancelled) => Ok(None),
        other => Err(failure(other)),
    }
}

/// stdin's lines for a menu: split on `\n`; a trailing empty line (the
/// final newline) is dropped, other empty lines are kept. Pure.
pub fn menu_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

const MIGRATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// The error text for anything but the expected response.
fn failure(r: Result<Response, String>) -> String {
    match r {
        Err(e) => e,
        Ok(Response::Error(e)) => e,
        Ok(other) => format!("unexpected response from the daemon: {}", other.kind()),
    }
}

fn expect_ok(req: Request) -> Result<(), String> {
    match ipc::request(&req) {
        Ok(Response::Ok) => Ok(()),
        other => Err(failure(other)),
    }
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

fn read_stdin() -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    std::io::stdin()
        .read_to_end(&mut buf)
        .map_err(|e| format!("read stdin: {e}"))?;
    Ok(buf)
}

fn png_kind(png: Vec<u8>, from: &str) -> Result<WireKind, String> {
    if !png.starts_with(PNG_MAGIC) {
        return Err(format!("{from} is not a PNG image"));
    }
    Ok(WireKind::Image {
        w: 0,
        h: 0,
        len: png.len() as u64,
        png,
    })
}

fn copy(src: CopySource) -> Result<(), String> {
    let kind = match src {
        CopySource::StdinText => {
            let bytes = read_stdin()?;
            if bytes.is_empty() {
                return Err("nothing to copy (stdin was empty)".into());
            }
            let text = String::from_utf8(bytes).map_err(|_| {
                format!(
                    "stdin is not UTF-8 text (for a PNG use `{} copy --image`)",
                    crate::brand::CLI
                )
            })?;
            WireKind::Text(text)
        }
        CopySource::StdinImage => png_kind(read_stdin()?, "stdin")?,
        CopySource::ImageFile(p) => {
            let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            png_kind(bytes, &p.display().to_string())?
        }
        CopySource::Files(files) => {
            let mut abs = Vec::with_capacity(files.len());
            for f in files {
                let a = std::path::absolute(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                if std::fs::symlink_metadata(&a).is_err() {
                    return Err(format!("{}: no such file or directory", f.display()));
                }
                abs.push(a);
            }
            WireKind::Files(abs)
        }
    };
    match ipc::request(&Request::Copy { kind }) {
        Ok(Response::Item(_)) => Ok(()),
        other => Err(failure(other)),
    }
}

fn get(index: usize) -> Result<WireItem, String> {
    match ipc::request(&Request::Get { index }) {
        Ok(Response::Item(it)) => Ok(it),
        other => Err(failure(other)),
    }
}

fn list(limit: Option<usize>) -> Result<Vec<WireItem>, String> {
    match ipc::request(&Request::List { limit }) {
        Ok(Response::Items(items)) => Ok(items),
        other => Err(failure(other)),
    }
}

fn paste(index: Option<usize>, image: bool, clipboard: bool) -> Result<(), String> {
    let index = match (index, image) {
        (Some(i), _) => i,
        (None, false) => 0,
        (None, true) => list(None)?
            .iter()
            .find(|it| matches!(it.kind, WireKind::Image { .. }))
            .map(|it| it.index)
            .ok_or("no image items")?,
    };
    let item = get(index)?;
    if image && !matches!(item.kind, WireKind::Image { .. }) {
        return Err(format!("item {index} is not an image"));
    }
    if clipboard {
        // The daemon dedupes it (moving it to the front) and writes the
        // clipboard without recording it twice.
        return match ipc::request(&Request::Copy { kind: item.kind }) {
            Ok(Response::Item(_)) => Ok(()),
            other => Err(failure(other)),
        };
    }
    let mut out = std::io::stdout().lock();
    let write = match &item.kind {
        WireKind::Text(t) => out.write_all(t.as_bytes()),
        WireKind::Image { png, .. } => {
            if std::io::stdout().is_terminal() {
                return Err(format!(
                    "refusing to write PNG bytes to a terminal; redirect it: {} paste > out.png",
                    crate::brand::CLI
                ));
            }
            out.write_all(png)
        }
        WireKind::Files(files) => files.iter().try_for_each(|f| {
            out.write_all(f.as_os_str().as_encoded_bytes())?;
            out.write_all(b"\n")
        }),
    };
    write
        .and_then(|()| out.flush())
        .map_err(|e| format!("write stdout: {e}"))
}

/// "12s", "5m", "3h", "4d".
pub fn age(captured_at: u64, now: u64) -> String {
    let s = now.saturating_sub(captured_at);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

fn human_bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{} KB", n / 1024),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

fn basename(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string_lossy().into_owned())
}

pub fn glyph(kind: &WireKind) -> &'static str {
    match kind {
        WireKind::Text(_) => "¶",
        WireKind::Image { .. } => "▣",
        WireKind::Files(_) => "▤",
    }
}

const LS_PREVIEW_CHARS: usize = 72;

/// One `pluck ls` line: `index  glyph  age  preview`.
pub fn ls_line(it: &WireItem, now: u64) -> String {
    let body = match &it.kind {
        WireKind::Text(t) => t
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>(),
        WireKind::Image { w, h, len, .. } => format!("{w}×{h} PNG, {}", human_bytes(*len)),
        WireKind::Files(f) => f.iter().map(|p| basename(p)).collect::<Vec<_>>().join(", "),
    };
    let mut preview = String::new();
    if it.pinned {
        preview.push_str("[pinned] ");
    }
    if let Some(l) = &it.label {
        preview.push_str(l);
        preview.push_str(": ");
    }
    preview.push_str(&body);
    if preview.chars().count() > LS_PREVIEW_CHARS {
        preview = preview.chars().take(LS_PREVIEW_CHARS - 1).collect();
        preview.push('…');
    }
    format!(
        "{:>3}  {}  {:>4}  {}",
        it.index,
        glyph(&it.kind),
        age(it.captured_at, now),
        preview
    )
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn ls(limit: Option<usize>) -> Result<(), String> {
    let now = unix_now();
    let mut out = std::io::stdout().lock();
    for it in list(limit)? {
        writeln!(out, "{}", ls_line(&it, now)).map_err(|e| format!("write stdout: {e}"))?;
    }
    Ok(())
}

/// `agent: installed, loaded, pid 7545, … (Pluck)`: the LaunchAgent's
/// state as `pluck status` and Settings print it. Pure.
pub fn agent_summary(
    installed: bool,
    status: Option<&crate::launchagent::AgentStatus>,
    label: &str,
) -> String {
    let mut parts = vec![if installed {
        "installed".to_string()
    } else {
        "not installed".to_string()
    }];
    match status {
        Some(st) => {
            parts.push("loaded".into());
            match st.pid {
                Some(pid) => parts.push(format!("pid {pid}")),
                None => parts.push(st.state.clone()),
            }
            if let Some(runs) = st.runs {
                parts.push(format!("runs {runs}"));
            }
            if let Some(e) = &st.last_exit {
                parts.push(format!("last exit {e}"));
            }
        }
        None => parts.push("not loaded".into()),
    }
    format!("agent: {} ({label})", parts.join(", "))
}

/// `agent_summary` for this machine (runs `launchctl print`).
pub fn agent_line() -> String {
    use crate::launchagent as la;
    agent_summary(la::is_installed(), la::status().as_ref(), &la::label())
}

/// `restarts since <log start>: N (last <time>)`. Pure.
pub fn restarts_summary(s: &crate::log::Starts) -> String {
    let mut line = format!(
        "restarts since {}: {}",
        s.log_start.as_deref().unwrap_or("log start"),
        s.count
    );
    if let Some(last) = &s.last {
        line.push_str(&format!(" (last {last})"));
    }
    line
}

/// `restarts since <log start>: N` from the current log file.
pub fn restarts_line() -> Option<String> {
    crate::log::starts().map(|s| restarts_summary(&s))
}

fn print_supervision() {
    println!("{}", agent_line());
    if let Some(l) = restarts_line() {
        println!("{l}");
    }
    if !crate::paths::home_overridden() && crate::launchagent::legacy_agent_loaded() {
        println!("{}", crate::launchagent::legacy_agent_warning());
    }
}

fn agent(a: AgentCmd) -> Result<(), String> {
    use crate::launchagent as la;
    let msg = match a {
        AgentCmd::Status => {
            println!("{}", agent_line());
            if let Some(p) = la::plist_path() {
                println!("plist {}", p.display());
            }
            if la::daemon_status().is_some() {
                println!("daemon answering");
            } else {
                match stop_reason() {
                    Some(why) => println!("daemon not running: {why}"),
                    None => println!("daemon not running"),
                }
            }
            return Ok(());
        }
        AgentCmd::Install => {
            // Mirror the choice in config.json (`autostart`), as Settings
            // does, so the daemon's startup check keeps it.
            crate::config::init();
            la::install()?;
            if la::no_launchctl() {
                format!(
                    "wrote the plist of {} ({}=1: not loaded)",
                    la::label(),
                    crate::paths::SCRATCH_ENV
                )
            } else {
                format!("installed and loaded {}", la::label())
            }
        }
        AgentCmd::Uninstall => {
            crate::config::init();
            la::uninstall(true)?;
            format!("unloaded and removed {}", la::label())
        }
        AgentCmd::Start => la::control_start()?,
        AgentCmd::Stop => la::control_stop()?,
        AgentCmd::Restart => la::control_restart()?,
    };
    println!("{msg}");
    Ok(())
}

/// `pluck doctor kludge`: the report from the daemon (launchd's
/// environment, what the panel sees), then from this terminal's.
fn doctor_kludge() {
    match ipc::request_timeout(&Request::DoctorKludge, Some(ipc::DOCTOR_TIMEOUT)) {
        Ok(Response::Text(t)) => println!("{t}"),
        Ok(other) => println!("the daemon: {}\n", failure(Ok(other))),
        Err(e) => println!("the daemon: {e}\n"),
    }
    println!(
        "{}",
        crate::sources::kludge::doctor::report(
            crate::sources::kludge::detect().as_deref(),
            "in this terminal"
        )
    );
}

/// `pluck status`'s Accessibility line, which `klug privacy` reads: None
/// when the daemon doesn't say (not macOS, or a daemon before 3.38.1).
fn accessibility_line(trusted: Option<bool>) -> Option<&'static str> {
    trusted.map(|t| {
        if t {
            "accessibility granted"
        } else {
            "accessibility NOT granted (System Settings → Privacy & Security → Accessibility)"
        }
    })
}

/// Why the daemon is not up, from its log (`log::last_stop`): Linux only,
/// where a daemon can be waiting for a display or have failed without
/// one. None elsewhere, and when the last run said nothing of the sort.
pub fn stop_reason() -> Option<String> {
    if cfg!(target_os = "linux") {
        crate::log::last_stop()
    } else {
        None
    }
}

fn status() -> Result<(), String> {
    let r = ipc::request(&Request::Status);
    if matches!(&r, Err(e) if e == ipc::DAEMON_NOT_RUNNING) {
        println!("not running");
        if let Some(why) = stop_reason() {
            println!("why: {why}");
        }
        print_supervision();
    }
    match r {
        Ok(Response::Status {
            pid,
            uptime_s,
            items,
            pinned,
            secrets,
            hotkeys_ok,
            version,
            accessibility,
        }) => {
            println!("running");
            println!("pid {pid}");
            println!("uptime {}", age(0, uptime_s));
            println!("items {items} ({pinned} pinned)");
            println!("secrets {secrets}");
            println!(
                "hotkeys {}",
                if hotkeys_ok { "ok" } else { "not registered" }
            );
            if let Some(line) = accessibility_line(accessibility) {
                println!("{line}");
            }
            println!("version {version}");
            if let Some(p) = ipc::socket_path() {
                println!("socket {}", p.display());
            }
            print_supervision();
            Ok(())
        }
        other => Err(failure(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_says_whether_accessibility_is_granted() {
        // What klug's privacy check reads (klugutils docs/plans/grant-once.md).
        assert_eq!(
            accessibility_line(Some(true)),
            Some("accessibility granted")
        );
        assert!(
            accessibility_line(Some(false))
                .unwrap()
                .starts_with("accessibility NOT granted")
        );
        assert_eq!(accessibility_line(None), None);
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    fn p(args: &[&str]) -> Result<Command, UsageError> {
        parse(&strings(args), &Launch::default())
    }

    fn launch(bundle_id: Option<&str>, stdin: Stdin, daemon_socket: bool) -> Launch {
        Launch {
            bundle_id: bundle_id.map(str::to_string),
            stdin,
            daemon_socket,
        }
    }

    #[test]
    fn launch_services_opens_settings() {
        // Finder / Spotlight / Dock: LaunchServices sets our bundle id.
        let ours = launch(Some("com.dhishumb.pluck"), Stdin::Other, true);
        assert_eq!(parse(&[], &ours), Ok(Command::Settings));
        // Even with no daemon, and whatever stdin is.
        let ours = launch(Some(BUNDLE_ID), Stdin::Data, false);
        assert_eq!(parse(&[], &ours), Ok(Command::Settings));
        // The older -psn_ argument means the same.
        let plain = launch(None, Stdin::Other, false);
        assert_eq!(
            parse(&strings(&["-psn_0_1"]), &plain),
            Ok(Command::Settings)
        );
        // An explicit command still wins over the bundle id.
        let ours = launch(Some(BUNDLE_ID), Stdin::Other, true);
        assert_eq!(parse(&strings(&["daemon"]), &ours), Ok(Command::Daemon));
        assert_eq!(parse(&strings(&["status"]), &ours), Ok(Command::Status));
    }

    #[test]
    fn a_terminal_shows_the_panel_or_runs_the_daemon() {
        // A shell inherits its terminal's bundle id, not ours.
        let term = launch(Some("com.dhishumb.plyterm"), Stdin::Other, true);
        assert_eq!(parse(&[], &term), Ok(Command::Show));
        // No daemon socket yet (a fresh machine): run the daemon.
        let fresh = launch(Some("com.dhishumb.plyterm"), Stdin::Other, false);
        assert_eq!(parse(&[], &fresh), Ok(Command::Daemon));
        assert_eq!(
            parse(&[], &launch(None, Stdin::Other, false)),
            Ok(Command::Daemon)
        );
    }

    #[test]
    fn piped_stdin_copies() {
        for socket in [true, false] {
            let piped = launch(Some("com.dhishumb.plyterm"), Stdin::Data, socket);
            assert_eq!(parse(&[], &piped), Ok(Command::Copy(CopySource::StdinText)));
        }
        assert!(is_bare(&[]));
        assert!(is_bare(&strings(&["-psn_0_1"])));
        assert!(!is_bare(&strings(&["show"])));
    }

    #[test]
    fn daemon_actions_parse() {
        assert_eq!(p(&["daemon"]), Ok(Command::Daemon));
        for (word, cmd) in [
            ("start", AgentCmd::Start),
            ("stop", AgentCmd::Stop),
            ("restart", AgentCmd::Restart),
            ("install", AgentCmd::Install),
            ("uninstall", AgentCmd::Uninstall),
            ("status", AgentCmd::Status),
        ] {
            assert_eq!(p(&["daemon", word]), Ok(Command::Agent(cmd)));
        }
        assert!(matches!(p(&["daemon", "reboot"]), Err(UsageError(_))));
        assert!(matches!(p(&["daemon", "start", "now"]), Err(UsageError(_))));
        assert_eq!(p(&["settings"]), Ok(Command::Settings));
        assert!(matches!(p(&["settings", "x"]), Err(UsageError(_))));
    }

    #[test]
    fn copy_with_files_is_a_files_copy() {
        assert_eq!(
            p(&["copy", "a", "b"]),
            Ok(Command::Copy(CopySource::Files(vec![
                "a".into(),
                "b".into()
            ])))
        );
        assert_eq!(p(&["copy"]), Ok(Command::Copy(CopySource::StdinText)));
        assert_eq!(
            p(&["copy", "--image"]),
            Ok(Command::Copy(CopySource::StdinImage))
        );
        assert_eq!(
            p(&["copy", "--image", "x.png"]),
            Ok(Command::Copy(CopySource::ImageFile("x.png".into())))
        );
        assert_eq!(
            p(&["copy", "--", "--image"]),
            Ok(Command::Copy(CopySource::Files(vec!["--image".into()])))
        );
        assert!(p(&["copy", "--image", "a.png", "b.png"]).is_err());
    }

    #[test]
    fn paste_takes_an_index() {
        assert_eq!(
            p(&["paste", "-n", "3"]),
            Ok(Command::Paste {
                index: Some(3),
                image: false,
                clipboard: false
            })
        );
        assert_eq!(
            p(&["paste", "--image", "--clipboard"]),
            Ok(Command::Paste {
                index: None,
                image: true,
                clipboard: true
            })
        );
        assert!(p(&["paste", "-n"]).is_err());
        assert!(p(&["paste", "-n", "x"]).is_err());
    }

    #[test]
    fn unknown_flags_and_commands_are_usage_errors() {
        assert!(matches!(p(&["paste", "--bogus"]), Err(UsageError(_))));
        assert!(matches!(p(&["copy", "--bogus"]), Err(UsageError(_))));
        assert!(matches!(p(&["--bogus"]), Err(UsageError(_))));
        assert!(matches!(p(&["frobnicate"]), Err(UsageError(_))));
        assert!(matches!(p(&["status", "extra"]), Err(UsageError(_))));
        assert!(matches!(p(&["rm"]), Err(UsageError(_))));
        assert!(matches!(p(&["pin", "1", "2"]), Err(UsageError(_))));
        assert_eq!(USAGE_EXIT, 2);
    }

    #[test]
    fn bare_invocation_depends_on_stdin() {
        let none = launch(None, Stdin::Other, false);
        assert_eq!(parse(&[], &none), Ok(Command::Daemon));
        let piped = launch(None, Stdin::Data, false);
        assert_eq!(parse(&[], &piped), Ok(Command::Copy(CopySource::StdinText)));
        // LaunchServices' process serial number is not a command: it
        // marks a Finder/Spotlight launch.
        assert_eq!(
            parse(&strings(&["-psn_0_12345"]), &none),
            Ok(Command::Settings)
        );
        // …and is ignored in front of a real command.
        assert_eq!(
            parse(&strings(&["-psn_0_12345", "ls"]), &none),
            Ok(Command::Ls { limit: None })
        );
    }

    /// 3.51.0: `pluck keys [--json|--tsv] [words]`.
    #[test]
    fn keys_parses_its_format_and_words() {
        let keys = |format, q: &str| {
            Ok(Command::Keys {
                format,
                query: q.into(),
            })
        };
        assert_eq!(p(&["keys"]), keys(KeysFormat::Text, ""));
        assert_eq!(p(&["keys", "--json"]), keys(KeysFormat::Json, ""));
        assert_eq!(
            p(&["keys", "copy", "--tsv", "json"]),
            keys(KeysFormat::Tsv, "copy json")
        );
        assert!(p(&["keys", "--json", "--tsv"]).is_err());
        assert!(p(&["keys", "--yaml"]).is_err());
    }

    /// `pluck keys --json` is the shared schema 1 and carries every row
    /// of the help, in the help's order; a query narrows it; text is the
    /// help's picture, never cut; nothing matching exits 1.
    #[test]
    fn pluck_keys_json_is_schema_1_with_every_row() {
        let cfg = crate::config::Config::default();
        let help = crate::keys::help(&cfg);
        let (json, code) = keys_output(&cfg, KeysFormat::Json, "");
        assert_eq!(code, 0);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schema"], 1);
        assert_eq!(v["product"], "pluck");
        let rows = v["keys"].as_array().unwrap();
        assert_eq!(rows.len(), help.rows().len());
        for (r, want) in rows.iter().zip(help.rows()) {
            assert_eq!(r["keys"], want.keys.as_str());
            assert_eq!(r["what"], want.what.as_str());
            assert_eq!(r["topic"], klug_help::topic_of(want));
            assert_eq!(r["section"], want.section.id());
        }
        // Every key of the table is in the export.
        for b in crate::keys::KEYS {
            for k in b.keys {
                assert!(
                    rows.iter()
                        .any(|r| klug_help::expand_keys(r["keys"].as_str().unwrap())
                            .iter()
                            .any(|x| x == k)),
                    "{k}"
                );
            }
        }
        // The Keys source reads the same.
        let parsed = crate::sources::keys::parse(&json).unwrap().rows();
        assert_eq!(parsed.len(), rows.len());
        let (tuck, _) = keys_output(&cfg, KeysFormat::Json, "tuck away");
        let v: serde_json::Value = serde_json::from_str(&tuck).unwrap();
        assert!(!v["keys"].as_array().unwrap().is_empty());
        assert!(v["keys"].as_array().unwrap().len() < rows.len());
        let (tsv, _) = keys_output(&cfg, KeysFormat::Tsv, "");
        assert_eq!(tsv.lines().count(), rows.len() + 1);
        assert!(tsv.starts_with("keys\twhat\ttopic\tsection\n"));
        let (text, code) = keys_output(&cfg, KeysFormat::Text, "tuck");
        assert_eq!(code, 0);
        assert!(
            text.contains("a run keeps going); again, from any app: back"),
            "{text}"
        );
        let (none, code) = keys_output(&cfg, KeysFormat::Json, "zzqqx");
        assert_eq!(code, 1);
        assert!(none.contains("\"keys\":[]"), "{none}");
    }

    #[test]
    fn simple_commands_parse() {
        assert_eq!(p(&["daemon"]), Ok(Command::Daemon));
        assert_eq!(p(&["ls"]), Ok(Command::Ls { limit: None }));
        assert_eq!(p(&["ls", "-n", "5"]), Ok(Command::Ls { limit: Some(5) }));
        assert_eq!(p(&["rm", "2"]), Ok(Command::Rm { index: 2 }));
        assert_eq!(p(&["pin", "0"]), Ok(Command::Pin { index: 0 }));
        assert_eq!(p(&["clear"]), Ok(Command::Clear));
        assert_eq!(p(&["show"]), Ok(Command::Show));
        assert_eq!(p(&["doctor", "kludge"]), Ok(Command::DoctorKludge));
        assert_eq!(p(&["doctor"]), Ok(Command::Doctor { json: false }));
        assert_eq!(p(&["doctor", "--json"]), Ok(Command::Doctor { json: true }));
        assert_eq!(
            p(&["store", "unlock"]),
            Ok(Command::Store(StoreCmd::Unlock { json: false }))
        );
        assert_eq!(
            p(&["store", "backup", "pre-3.17.1", "--json"]),
            Ok(Command::Store(StoreCmd::Backup {
                label: "pre-3.17.1".into(),
                json: true
            }))
        );
        assert!(p(&["store", "backup"]).is_err(), "needs a label");
        assert!(p(&["store", "unlock", "x"]).is_err());
        assert!(p(&["doctor", "x"]).is_err());
        use crate::storecli::{RecoveryCmd, StoreCmd};
        assert_eq!(
            p(&["store", "export", "/tmp/x"]),
            Ok(Command::Store(StoreCmd::Export {
                file: "/tmp/x".into(),
                json: false
            }))
        );
        assert_eq!(
            p(&["store", "import", "/tmp/x", "--replace", "--json"]),
            Ok(Command::Store(StoreCmd::Import {
                file: "/tmp/x".into(),
                replace: true,
                json: true
            }))
        );
        assert!(p(&["store", "export"]).is_err(), "needs a file");
        assert!(
            p(&["store", "export", "/a", "/b"]).is_err(),
            "no passphrase argument"
        );
        assert!(p(&["store", "export", "/a", "--replace"]).is_err());
        assert!(
            p(&["store", "recover", "AGE-SECRET-KEY-1X"]).is_err(),
            "never in argv"
        );
        assert_eq!(
            p(&["store", "seal", "--check", "--json"]),
            Ok(Command::Store(StoreCmd::Seal {
                check: true,
                json: true
            }))
        );
        assert_eq!(
            p(&["recovery", "create"]),
            Ok(Command::Recovery(RecoveryCmd::Create))
        );
        assert_eq!(
            p(&["recovery", "rotate"]),
            Ok(Command::Recovery(RecoveryCmd::Rotate))
        );
        assert_eq!(
            p(&["recovery", "status", "--json"]),
            Ok(Command::Recovery(RecoveryCmd::Status { json: true }))
        );
        assert!(p(&["recovery", "create", "--json"]).is_err());
        assert!(p(&["recovery"]).is_err());
        assert_eq!(p(&["note"]), Ok(Command::Note));
        assert!(p(&["note", "extra"]).is_err(), "no arguments");
        assert_eq!(p(&["import-curl"]), Ok(Command::ImportCurl));
        assert!(
            p(&["import-curl", "curl x"]).is_err(),
            "never a command in argv"
        );
        assert_eq!(p(&["status"]), Ok(Command::Status));
        assert_eq!(p(&["migrate"]), Ok(Command::Migrate));
        assert_eq!(p(&["--version"]), Ok(Command::Version));
        assert_eq!(p(&["-h"]), Ok(Command::Help));
    }

    #[test]
    fn menu_parses_its_prompt_and_nothing_else() {
        assert_eq!(p(&["menu"]), Ok(Command::Menu { prompt: None }));
        assert_eq!(
            p(&["menu", "--prompt", "x"]),
            Ok(Command::Menu {
                prompt: Some("x".into())
            })
        );
        assert_eq!(
            p(&["menu", "-p", "Pick a host"]),
            Ok(Command::Menu {
                prompt: Some("Pick a host".into())
            })
        );
        assert!(matches!(p(&["menu", "extra"]), Err(UsageError(_))));
        assert!(matches!(p(&["menu", "--prompt"]), Err(UsageError(_))));
        assert!(matches!(p(&["menu", "--bogus"]), Err(UsageError(_))));
    }

    #[test]
    fn menu_lines_keep_inner_empty_lines_only() {
        assert_eq!(menu_lines("a\nb\n"), ["a", "b"]);
        assert_eq!(menu_lines("a\nb"), ["a", "b"]);
        assert_eq!(menu_lines("a\n\nb\n"), ["a", "", "b"]);
        assert_eq!(menu_lines("a\n\n"), ["a", ""]);
        assert!(menu_lines("").is_empty());
        assert_eq!(menu_lines("\n"), [""]);
    }

    #[test]
    fn ls_lines_have_index_glyph_age_preview() {
        let it = WireItem {
            index: 3,
            id: 9,
            captured_at: 1000,
            label: None,
            slot: None,
            pinned: false,
            kind: WireKind::Text("hello\nworld".into()),
            truncated: false,
        };
        assert_eq!(ls_line(&it, 1125), "  3  ¶    2m  hello world");
        let files = WireItem {
            kind: WireKind::Files(vec!["/a/x.txt".into(), "/b/y".into()]),
            pinned: true,
            ..it.clone()
        };
        assert_eq!(ls_line(&files, 1000), "  3  ▤    0s  [pinned] x.txt, y");
        let img = WireItem {
            kind: WireKind::Image {
                w: 4,
                h: 2,
                len: 2048,
                png: Vec::new(),
            },
            ..it
        };
        assert_eq!(ls_line(&img, 1000 + 7200), "  3  ▣    2h  4×2 PNG, 2 KB");
    }

    #[test]
    fn usage_is_aligned_and_names_the_command() {
        let u = usage();
        assert!(u.starts_with("Usage:\n"));
        let rows: Vec<&str> = u.lines().skip(1).take_while(|l| !l.is_empty()).collect();
        assert_eq!(rows.len(), USAGE_ROWS.len());
        let col = rows[2].find("open the Settings").unwrap();
        for r in rows.iter().filter(|r| !r.contains("--version")) {
            assert!(r.starts_with("  "), "{r:?}");
            assert_eq!(&r[col - 2..col], "  ", "{r:?}");
            assert_ne!(
                &r[col..col + 1],
                " ",
                "descriptions start in one column: {r:?}"
            );
        }
        assert!(
            rows[2]
                .trim_start()
                .starts_with(&format!("{} settings", crate::brand::CLI))
        );
        assert!(u.contains(&format!("also: {}.app)", crate::brand::APP_NAME)));
        assert!(u.contains(crate::brand::HOME_ENV));
    }

    #[test]
    fn age_buckets() {
        assert_eq!(age(10, 5), "0s");
        assert_eq!(age(0, 59), "59s");
        assert_eq!(age(0, 3599), "59m");
        assert_eq!(age(0, 86400 * 3), "3d");
    }
}
