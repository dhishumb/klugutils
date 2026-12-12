//! Ermine: a keyboard-driven browser in the spirit of qutebrowser, on Chromium (CEF).
//!
//! Process entry: CLI flags, CEF bootstrap, winit event loop. The architecture:
//! - CEF (Chromium) in a native child view, pumped from the winit event loop
//!   (`external_message_pump`), no polling timers.
//! - egui/wgpu chrome (tab bar + status bar + command line) drawn in the same window.
//! - Modal keyboard input: `on_pre_key_event` intercepts keys before the page.
//! - The shell (`shell.rs`, `shell/*.rs`) lives in a main-thread `thread_local` so CEF
//!   callbacks can route keys and run commands synchronously; `ermine_core` holds the
//!   engine-agnostic logic, `rpc.rs` serves the socket described in `docs/RPC.md`.
//!
//! The binary must run from the bundle `cargo xtask bundle` assembles (the CEF framework
//! and resources live next to it). `docs/dev/ARCHITECTURE.md` describes the processes,
//! threads and the paths of keys, commands and RPC requests through this crate;
//! `docs/dev/BUILDING.md` covers building and running it.

mod auth;
mod blocking;
mod cookies;
mod cover;
mod custom_schemes;
mod early;
mod entra;
mod fetch;
mod greasemonkey;
mod hang;
mod hardening;
mod history;
mod keymap;
mod logbuf;
mod logfiles;
#[cfg(target_os = "macos")]
mod mac;
mod passwords;
mod private;
mod process;
mod qos;
mod rpc;
mod safety;
mod scheme;
mod secret_service;
mod session;
mod shell;
mod site_settings;
mod spellcheck;
mod startup;
mod store;
mod tracking;
mod ui;
mod upgrade;

use cef::{args::Args, *};
use std::{path::PathBuf, sync::OnceLock};
use winit::event_loop::EventLoopProxy;

/// Events sent to the winit loop from CEF callbacks or other threads.
#[derive(Debug)]
pub enum UserEvent {
    /// CEF asked for `do_message_loop_work` after `delay_ms` (0 = now).
    CefWork { delay_ms: i64 },
    /// CEF's browser-process context is initialized; browsers may be created.
    CefReady,
    /// A browser-level event forwarded to the shell.
    Browser(shell::BrowserEvent),
    /// Orderly quit (Cmd-Q, `:quit`).
    Quit,
    /// Run deferred shell work queued from a re-entrant CEF callback.
    Wake,
    /// The system woke from sleep, its screens woke or the session was unlocked (macOS):
    /// pump Chromium now (`shell/watch.rs`).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    SystemWoke(&'static str),
    /// The history worker finished reading the completion table.
    HistoryLoaded(Vec<history::Entry>),
    /// A prompt raised from any thread (CEF's IO thread for HTTP auth).
    Prompt(shell::Prompt),
    /// Shell work from another thread (process exit, userscript commands, editor saves).
    Call(shell::ShellCall),
}

static PROXY: OnceLock<EventLoopProxy<UserEvent>> = OnceLock::new();

pub fn send(event: UserEvent) {
    if let Some(proxy) = PROXY.get() {
        let _ = proxy.send_event(event);
    }
}

pub fn request_quit() {
    send(UserEvent::Quit);
}

/// The log target of the lines every log keeps, whatever `RUST_LOG` says (info and up):
/// the start line, the startup milestones (`startup.rs`) and what the window did about
/// the keyboard (`cover.rs`). Without `RUST_LOG` everything else is errors only.
pub const NOTICE: &str = "ermine_notice";

/// The log filter: `RUST_LOG` (errors only without it), plus [`NOTICE`] at info.
fn log_filter(rust_log: Option<&str>) -> String {
    match rust_log.map(str::trim).filter(|s| !s.is_empty()) {
        Some(spec) => format!("{spec},{NOTICE}=info"),
        None => format!("error,{NOTICE}=info"),
    }
}

/// Ermine's home directory: `$ERMINE_DIR`, else `~/.klugutils/data/ermine`, whether or not
/// it exists (`ermine_rpc::ermine_dir`, the one rule for the browser and its clients). Holds `config.toml`, the Chromium profile under `cache/`, logs and sessions.
pub fn ermine_dir() -> PathBuf {
    ermine_rpc::ermine_dir()
}

/// The home directory holds history, bookmarks, sessions, cookies and the log: it is this
/// user's only. Created 0700; an existing one that others could read is tightened to
/// 0700. Everything in it is made 0600 (directories 0700) by `private::tighten_home`.
fn make_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let mode = std::fs::metadata(dir)?.permissions().mode();
    if mode & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Where the bundle keeps its plugins and its executables, `(plugins, bin)`: macOS
/// `Ermine.app/Contents/Resources/plugins` and `Contents/MacOS`, Linux `plugins/` and the
/// bundle directory (`cargo xtask bundle` copies them there).
pub fn plugin_dirs() -> (PathBuf, PathBuf) {
    let bin = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_default();
    let plugins = if cfg!(target_os = "macos") {
        bin.parent()
            .map(|c| c.join("Resources"))
            .unwrap_or_default()
            .join("plugins")
    } else {
        bin.join("plugins")
    };
    (plugins, bin)
}

/// The starter `config.toml`, its plugin lines naming this bundle's plugins.
pub fn config_template() -> String {
    let (plugins, bin) = plugin_dirs();
    ermine_core::config::config_template(&plugins.to_string_lossy(), &bin.to_string_lossy())
}

/// The config files in Ermine's home directory, for this bundle ([`write_config_files`]).
fn write_config_template() {
    let (plugins, bin) = plugin_dirs();
    write_config_files(&ermine_dir(), &plugins, &bin);
}

/// A first start (or one after an older Ermine left only its one-line header) gets a
/// `config.toml` of commented-out examples to start from: every line is a comment, so
/// nothing changes until the user uncomments one. A file with anything else in it is
/// the user's and is never touched; `config.example.toml` (the template, then every
/// setting at its default) is rewritten when it differs (a new version, a moved bundle)
/// and left alone otherwise. `extras.toml` gets the bundled ermine-extras' settings,
/// commented out, when it is missing. A file that cannot be read or written is skipped:
/// Ermine starts on its defaults.
///
/// Since 1.14.1 a `config.toml` of the user's that predates the template's plugin section
/// gets that section inserted once (`offer_plugin_section`: comments only, above the first
/// table). `config-offered` in the home directory records that the offer was made (a line
/// `plugins`), so a section the user deleted stays deleted.
fn write_config_files(dir: &std::path::Path, plugins: &std::path::Path, bin: &std::path::Path) {
    let path = dir.join("config.toml");
    let text = std::fs::read_to_string(&path).ok();
    let template =
        || ermine_core::config::config_template(&plugins.to_string_lossy(), &bin.to_string_lossy());
    let offered_path = dir.join("config-offered");
    let offered = std::fs::read_to_string(&offered_path).unwrap_or_default();
    let already = offered.lines().any(|l| l == "plugins");
    let settled = if ermine_core::config::wants_template(text.as_deref()) {
        std::fs::write(&path, template()).is_ok()
    } else if let Some(text) = text.as_deref().filter(|_| !already) {
        use ermine_core::config::PluginOffer;
        match ermine_core::config::offer_plugin_section(
            text,
            &plugins.to_string_lossy(),
            &bin.to_string_lossy(),
        ) {
            PluginOffer::Insert(new) => std::fs::write(&path, new).is_ok(),
            PluginOffer::Settled => true,
            PluginOffer::Unparsable => false,
        }
    } else {
        false
    };
    if settled && !already {
        let _ = std::fs::write(&offered_path, format!("{offered}plugins\n"));
    }
    let example =
        ermine_core::config::config_example(&plugins.to_string_lossy(), &bin.to_string_lossy());
    let path = dir.join("config.example.toml");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(example.as_str()) {
        let _ = std::fs::write(&path, example);
    }
    let path = dir.join("extras.toml");
    if !path.exists() {
        let _ = std::fs::write(&path, ermine_core::config::EXTRAS_TEMPLATE);
    }
}

/// Test instances (`ERMINE_TEST_BACKGROUND=1`, or `ERMINE_TEST_MOCK_KEYCHAIN=1`) encrypt
/// the profile's cookies with Chromium's mock key (`--use-mock-keychain`, macOS) instead
/// of a key in the login Keychain: a scratch home directory would otherwise add a
/// Keychain item per run, and a test must not touch the user's Keychain. On Linux the
/// same test instances take `--password-store=basic` (`early::password_store`), so they
/// add no item to the Secret Service of the session they run in.
pub fn test_mock_keychain() -> bool {
    test_background() || std::env::var_os("ERMINE_TEST_MOCK_KEYCHAIN").is_some()
}

/// `ERMINE_TEST_BACKGROUND=1`: a test instance starts behind the app in front and its
/// windows open inactive, so a test never takes the user's typing (RPC-driven checks need
/// no activation; macOS only).
pub fn test_background() -> bool {
    std::env::var_os("ERMINE_TEST_BACKGROUND").is_some()
}

/// `ermine --hidden`: the browser starts without showing its window and serves RPC
/// (Pluck's text search with Ermine closed) until something asks for its UI, which shows
/// the window and runs the start it skipped (`ermine_core::hidden`, `shell::Shell::promote`),
/// or until it has been idle for a while.
pub fn hidden_start() -> bool {
    static HIDDEN: OnceLock<bool> = OnceLock::new();
    *HIDDEN.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        // The flag spelled out here too, for the interface audit's list of flags.
        args.iter().any(|a| a == "--hidden") && ermine_core::hidden::requested(&args)
    })
}

/// Linux: the login keyring was locked (or missing, or silent) when the browser started
/// (`secret_service::at_start`). Asking it anything would raise its unlock dialog, so this
/// run's Chromium profile is a throwaway one (`throwaway_profile`: cookies, site data and
/// the HTTP cache are not kept), Chromium takes `--password-store=basic`, and the store
/// stays closed; the statusbar says so in one line. Test instances never look.
pub fn in_memory_profile() -> bool {
    cfg!(target_os = "linux")
        && !test_mock_keychain()
        && secret_service::at_start().keep_chromium_away()
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The Chromium version CEF was built from, in full (`156.0.8078.88`). The user agent keeps
/// Chrome's reduced form (`156.0.0.0`, `spawn.rs`), as Chrome does.
pub fn chromium_version() -> String {
    use cef::sys::{
        CHROME_VERSION_BUILD, CHROME_VERSION_MAJOR, CHROME_VERSION_MINOR, CHROME_VERSION_PATCH,
    };
    format!(
        "{CHROME_VERSION_MAJOR}.{CHROME_VERSION_MINOR}.{CHROME_VERSION_BUILD}.{CHROME_VERSION_PATCH}"
    )
}

/// The day the CEF build index (`cef-builds.spotifycdn.com`) published the CEF Ermine is
/// built with (the macOS arm64 minimal distribution). CEF's headers carry no date, so it
/// is kept here; `cargo xtask cef-check` fails while it does not match the CEF in use.
pub const CEF_BUILD_DATE: &str = "2026-11-07";

/// Whole days from `date` (`YYYY-MM-DD`) to `now_secs` (Unix time), or None when `date`
/// does not parse.
pub fn days_since(date: &str, now_secs: u64) -> Option<i64> {
    let mut parts = date.splitn(3, '-').map(|p| p.parse::<i64>());
    let (y, m, d) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Days from the civil date (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(now_secs as i64 / 86400 - days)
}

/// `--version` / `--help` / `--check-config` answer before CEF is loaded. CEF sub-processes
/// are launched with `--type=...` as their first argument, so they never match here.
fn handle_cli_flags() {
    match std::env::args().nth(1).as_deref() {
        Some("--version" | "-V") => {
            println!("ermine {VERSION}");
            std::process::exit(0);
        }
        Some("--check-config") => std::process::exit(check_config()),
        Some("keys") => {
            let args: Vec<String> = std::env::args().skip(2).collect();
            std::process::exit(keys_cli(&args));
        }
        Some("store") => {
            let args: Vec<String> = std::env::args().skip(2).collect();
            std::process::exit(store::cli::run(&args));
        }
        Some("--help" | "-h") => {
            println!(
                "ermine {VERSION}\n\nusage: ermine [-f] [--hidden] [URL...] [:command ...]\n\n  -f, --foreground  stay attached to the terminal (default: run in the background,\n                    log to ~/.ermine/ermine.log)\n  --hidden          start without a window, for RPC (Pluck's text search); the window\n                    shows when something asks for it (`ermine`, `ermine-cli open`),\n                    else Ermine quits after 5 minutes without a request\n  -V, --version     print the version\n  --check-config    check config.toml and autoconfig.toml (deprecated and unknown\n                    names, bad values and bindings); exit 1 if anything is listed\n  -h, --help        print this help\n  keys [--json|--tsv] [QUERY]\n                    every key in effect by topic (as `:keys`), without starting\n  store VERB        the encrypted store (history, sessions): status, export FILE,\n                    import FILE [--replace], seal [--check], recover, unlock\n                    (`ermine store` lists them)\n\n\
                 While Ermine runs, `ermine URL` opens the URL in it.\n\
                 ERMINE_DIR overrides the home directory (default ~/.klugutils/data/ermine).\n\
                 RUST_LOG=ermine=debug traces keys, modes and commands."
            );
            std::process::exit(0);
        }
        _ => {}
    }
}

/// `ermine keys [--json|--tsv] [QUERY...]`: every key in effect by topic, from the
/// defaults and the bindings in config.toml / autoconfig.toml, read the way a start reads
/// them. Answers before CEF, the profile or the store is touched: nothing is created or
/// written, so it runs with no display and beside a running Ermine.
fn keys_cli(args: &[String]) -> i32 {
    let dir = ermine_dir();
    let mut cfg = ermine_core::config::Config::new();
    for name in ["config.toml", "autoconfig.toml"] {
        if let Ok(text) = std::fs::read_to_string(dir.join(name))
            && let Err(e) = cfg.load_toml(&text, ermine_core::check::scope_of(name))
        {
            eprintln!("ermine keys: {name}: {e} (its bindings are left out)");
        }
    }
    let mac = cfg!(target_os = "macos");
    let bindings = ermine_core::help::effective_bindings(&cfg, mac);
    let registry = ermine_core::commands::builtin_commands();
    match ermine_core::help::keys_command(args, &bindings, &registry, mac) {
        Ok(out) => {
            use std::io::Write;
            // A closed pipe (`| head`) is not an error worth a panic.
            let _ = std::io::stdout().write_all(out.as_bytes());
            0
        }
        Err(usage) => {
            eprintln!("{usage}");
            2
        }
    }
}

/// `ermine --check-config`: read the config files the way a start does and print what
/// `ermine_core::check` finds. 0 when clean, 1 when anything is listed or a file could not
/// be read.
fn check_config() -> i32 {
    let dir = ermine_dir();
    let mut texts = Vec::new();
    let mut unreadable = 0;
    for name in ["config.toml", "autoconfig.toml"] {
        let path = dir.join(name);
        match std::fs::read_to_string(&path) {
            Ok(text) => texts.push((name, text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                println!("{}: {e}", path.display());
                unreadable += 1;
            }
        }
    }
    let files: Vec<(&str, &str)> = texts.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let findings = ermine_core::check::check(&files);
    let checked: Vec<&str> = files.iter().map(|(n, _)| *n).collect();
    print!(
        "{}",
        ermine_core::check::report(&dir.display().to_string(), &checked, &findings)
    );
    i32::from(!findings.is_empty() || unreadable > 0)
}

wrap_app! {
    struct ErmineCefApp;

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let Some(cmd) = command_line else { return };
            // Cookies and other profile secrets are encrypted with a key from the login
            // Keychain (`keychain_service_name` in `main`); test instances use Chromium's
            // fixed mock key instead, so a test never reads or adds a Keychain item.
            if test_mock_keychain() {
                cmd.append_switch(Some(&CefString::from("use-mock-keychain")));
            }
            // Route HTTP/proxy auth challenges to `RequestHandler::get_auth_credentials` instead
            // of Chromium's native "Sign in" dialog (verified: without this the callback never fires).
            cmd.append_switch(Some(&CefString::from("disable-chrome-login-prompt")));
            // CEF can only be parented into a native window on X11 (CEF issue #2804).
            if cfg!(target_os = "linux") {
                cmd.append_switch_with_value(
                    Some(&CefString::from("ozone-platform")),
                    Some(&CefString::from("x11")),
                );
            }
            // auth.kerberos.*, content.proxy, the colour scheme, the process model, low-end
            // mode and smooth scrolling are command-line switches, read from the config
            // before CEF starts (`early.rs`).
            if _process_type.is_none_or(|t| t.to_string().is_empty()) {
                // Device APIs without UI (`hardening.rs`); Chromium passes the switch on to
                // the renderers.
                cmd.append_switch_with_value(
                    Some(&CefString::from("disable-blink-features")),
                    Some(&CefString::from(hardening::DISABLED_BLINK_FEATURES)),
                );
                let mut switches = early::switches(early::load());
                switches.push(("disable-features", Some(early::DISABLED_FEATURES.into())));
                switches.push(("disable-features", Some(early::QUIET_FEATURES.into())));
                switches.extend(early::LEAN_SWITCHES.iter().map(|s| (*s, None)));
                switches.extend(early::QUIET_SWITCHES.iter().map(|s| (*s, None)));
                // Linux: the cookie key in the Secret Service (`early::password_store`),
                // unless Ermine was started with a `--password-store` of its own.
                // A locked keyring: a throwaway profile and `basic`, so Chromium raises
                // no unlock dialog (`in_memory_profile`).
                let store = early::password_store(
                    cfg!(target_os = "linux"),
                    test_mock_keychain(),
                    in_memory_profile(),
                );
                if let Some(store) = store
                    && cmd.has_switch(Some(&CefString::from("password-store"))) == 0
                {
                    switches.push(("password-store", Some(store.into())));
                }
                if cfg!(target_os = "macos") {
                    switches.push(("disable-features", Some(early::MAC_DISABLED_FEATURES.into())));
                }
                for (name, value) in switches {
                    match value {
                        Some(mut v) => {
                            // Feature lists add to what the command line already names.
                            let key = CefString::from(name);
                            if name.ends_with("-features") && cmd.has_switch(Some(&key)) != 0 {
                                let had = CefString::from(&cmd.switch_value(Some(&key))).to_string();
                                if !had.is_empty() {
                                    v = format!("{had},{v}");
                                }
                            }
                            // A proxy URL may carry a user name and password without
                            // a scheme the redaction would see.
                            if name.starts_with("proxy-") {
                                tracing::info!("switch: --{name}=(set)");
                            } else {
                                tracing::info!("switch: --{name}={v}");
                            }
                            cmd.append_switch_with_value(
                                Some(&CefString::from(name)),
                                Some(&CefString::from(v.as_str())),
                            )
                        }
                        None => {
                            tracing::info!("switch: --{name}");
                            cmd.append_switch(Some(&CefString::from(name)))
                        }
                    }
                }
            }
        }

        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
            let Some(registrar) = registrar else { return };
            for scheme in scheme::SCHEMES {
                registrar.add_custom_scheme(Some(&CefString::from(scheme)), scheme::scheme_options());
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(ErmineBrowserProcessHandler::new())
        }
    }
}

wrap_browser_process_handler! {
    struct ErmineBrowserProcessHandler;

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            send(UserEvent::CefReady);
        }

        fn on_schedule_message_pump_work(&self, delay_ms: i64) {
            // May be called from any thread.
            send(UserEvent::CefWork { delay_ms });
        }
    }
}

/// `ermine URL` while another Ermine owns this home directory: hand the arguments to it
/// over RPC (`instance.open`, honouring `new_instance_open_target`) and exit. Without
/// this, Chromium's profile lock makes the second process fail. `ERMINE_NEW_INSTANCE=1`
/// skips the hand-off (a stale socket is ignored either way).
fn forward_to_running_instance() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a.starts_with("--type=")) {
        return; // a CEF sub-process (Linux single-binary mode)
    }
    if std::env::var_os("ERMINE_NEW_INSTANCE").is_some() {
        return;
    }
    let path = ermine_rpc::socket_path();
    let Ok(mut client) = ermine_rpc::Client::connect_to(&path) else {
        return;
    };
    // A hidden start finds Ermine running: that one serves the RPC asked for, and is
    // neither shown nor given a start page.
    if hidden_start() {
        eprintln!("ermine: already running; nothing to start hidden");
        std::process::exit(0);
    }
    let _ = client.set_timeout(Some(std::time::Duration::from_secs(10)));
    let (commands, urls): (Vec<String>, Vec<String>) = args
        .into_iter()
        .filter(|a| a != "-f" && a != "--foreground")
        .partition(|a| a.starts_with(':'));
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    match client.call(
        "instance.open",
        serde_json::json!({"urls": urls, "commands": commands, "cwd": cwd}),
    ) {
        Ok(result) => {
            for m in ermine_rpc::messages_of(&result) {
                eprintln!("ermine: {}: {}", m.level, m.text);
            }
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!(
                "ermine: the running instance did not take the arguments ({e}); starting anew"
            );
        }
    }
}

/// Started from a terminal: re-launch detached (new process group, output to
/// `~/.ermine/ermine.log`) and exit, so the shell prompt comes back. `-f`/`--foreground`
/// or `ERMINE_FOREGROUND=1` keeps the process attached (and the log on stderr).
fn detach_from_terminal() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a.starts_with("--type=")) {
        return;
    }
    if std::env::var_os("ERMINE_FOREGROUND").is_some()
        || args.iter().any(|a| a == "-f" || a == "--foreground")
        || unsafe { libc::isatty(2) } == 0
    {
        return;
    }
    let dir = ermine_dir();
    let log = dir.join("ermine.log");
    let _ = std::fs::create_dir_all(&dir);
    // Appended to, not rewritten: the last hour stays (errors: a day; `logfiles.rs`).
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
    else {
        return;
    };
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    use std::os::unix::process::CommandExt;
    let Ok(out) = file.try_clone() else {
        return;
    };
    let mut cmd = std::process::Command::new(exe);
    process::restore_umask(&mut cmd);
    // The store key, read here where a Keychain dialog has a terminal in front of it,
    // goes to the detached process through a pipe: the browser reads the Keychain
    // without dialogs (`store::probe_key`), so a build macOS has not been told to trust
    // yet still opens its store when started from a terminal.
    let handed = match store::load_key(&dir) {
        Ok(Some(k)) => store::hand_key(&mut cmd, &dir, &k)
            .inspect_err(|e| eprintln!("ermine: the store key stays here ({e})"))
            .ok(),
        _ => None,
    };
    cmd.args(&args)
        .env("ERMINE_FOREGROUND", "1")
        .env_remove("__CFBundleIdentifier")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(out))
        .stderr(std::process::Stdio::from(file))
        .process_group(0);
    let spawned = cmd.spawn();
    drop(handed);
    match spawned {
        Ok(_) => {
            eprintln!(
                "ermine: running in the background (log: {}); -f keeps it in the terminal",
                log.display()
            );
            std::process::exit(0);
        }
        Err(e) => eprintln!("ermine: could not detach ({e}); staying in the foreground"),
    }
}

/// Linux: Ermine is an X11 window (on Wayland, through XWayland), so with no `DISPLAY` there
/// is nothing to open one on. Said before anything else starts (the store, the keyring, a
/// detached copy whose words would only reach the log), so a start from an ssh session or a
/// unit with no display ends at once with the reason. CEF's sub-processes never get here.
fn refuse_without_display() {
    #[cfg(target_os = "linux")]
    {
        let sub = std::env::args()
            .nth(1)
            .is_some_and(|a| a.starts_with("--type="));
        if !sub && std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) {
            no_window("DISPLAY is not set");
        }
    }
}

/// The browser cannot open its window: one plain line on stderr (the log, for a detached
/// start) and exit 1.
fn no_window(why: &str) -> ! {
    eprintln!(
        "ermine: no display to open a window on ({why}); Ermine needs an X display (DISPLAY=:0, or XWayland)"
    );
    std::process::exit(1);
}

/// A previous Ermine may still be shutting down (`:restart`, a quick relaunch): wait a few
/// seconds for Chromium's profile lock to go instead of failing `cef::initialize`.
fn wait_for_profile_unlock() {
    let lock = ermine_dir()
        .join("cache")
        .join("cef")
        .join("default")
        .join("SingletonLock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let mut waited = false;
    while lock.symlink_metadata().is_ok() && std::time::Instant::now() < deadline {
        // `host-pid`: a lock whose process is gone (killed, or ended by the shutdown
        // guard) is stale, and Chromium takes it over.
        if lock_owner_gone(&lock) {
            break;
        }
        if !waited {
            eprintln!("ermine: waiting for the previous instance to release the profile...");
            waited = true;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Chromium's `SingletonLock` points at `host-pid`: true when that process is not alive.
fn lock_owner_gone(lock: &std::path::Path) -> bool {
    let Ok(target) = std::fs::read_link(lock) else {
        return false;
    };
    let target = target.to_string_lossy();
    let Some(pid) = target
        .rsplit_once('-')
        .and_then(|(_, p)| p.parse::<libc::pid_t>().ok())
    else {
        return false;
    };
    // SAFETY: kill with signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid, 0) };
    r != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// `ERMINE_TEST_INVISIBLE=1` (tests): windows are created and never shown, so a test
/// drives a real engine with no window on screen (the stall and soak tests); RPC does not
/// raise them. Not a hidden start: the instance behaves as a shown one otherwise.
pub fn test_invisible() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ERMINE_TEST_INVISIBLE").is_some_and(|v| v == "1"))
}

fn main() {
    // Everything Ermine, Chromium and the processes they start create is this user's
    // only (`private.rs`).
    private::set_umask();
    // A key handed across the exec (the detach below, `:restart`): taken while there is
    // one thread, so the variable and the pipe reach no helper.
    store::take_handed_key();
    // A shell started from another app (plyterm) inherits that app's bundle id from Launch
    // Services; CoreFoundation would take it as ours. Still single-threaded here.
    #[cfg(target_os = "macos")]
    if std::env::var_os("__CFBundleIdentifier").is_some_and(|v| v != "com.dhishumb.ermine") {
        unsafe { std::env::remove_var("__CFBundleIdentifier") };
    }
    handle_cli_flags();
    forward_to_running_instance();
    refuse_without_display();
    // Files never moved to ~/.klugutils/data/ermine: asked before the folder is made just
    // below; said on the terminal now (the detached copy started next finds the folder
    // made) and logged once the log is up. Ermine carries on with the new folder.
    let unmigrated = if !std::env::args()
        .nth(1)
        .is_some_and(|a| a.starts_with("--type="))
    {
        let line = ermine_rpc::unmigrated_line();
        if let Some(l) = &line
            && std::io::IsTerminal::is_terminal(&std::io::stderr())
        {
            eprintln!("{l}");
        }
        let _ = make_private_dir(&ermine_dir());
        write_config_template();
        line
    } else {
        None
    };
    detach_from_terminal();
    let subprocess = std::env::args()
        .nth(1)
        .is_some_and(|a| a.starts_with("--type="));
    if !subprocess {
        // Started by a launcher that throws output away (Pluck: stdio on /dev/null): the
        // log goes to ermine.log instead, so a start that goes wrong can be read later.
        logfiles::discarded_stdio_to_log(&ermine_dir());
        // The logs keep the last hour (errors: a day), trimmed in place: stdout and
        // stderr append from here on (`logfiles.rs`).
        logfiles::append_stdio();
        logfiles::trim_all(&ermine_dir());
    }
    wait_for_profile_unlock();
    // Colour only for a terminal: in a log file the codes are noise that breaks grep.
    let rust_log = std::env::var("RUST_LOG").ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::builder().parse_lossy(log_filter(rust_log.as_deref())),
        )
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_writer(logbuf::Tee)
        .init();
    logfiles::install_panic_hook();
    if !subprocess {
        private::tighten_home(&ermine_dir());
    }

    if subprocess {
        tracing::info!(pid = std::process::id(), "ermine {VERSION} starting");
    } else {
        // The first line of every start, whatever `RUST_LOG` says.
        tracing::info!(
            target: NOTICE,
            pid = std::process::id(),
            parent = %logfiles::parent_name(),
            display = %std::env::var("DISPLAY").unwrap_or_default(),
            "ermine {VERSION} starting (Chromium's own log: {})",
            ermine_dir().join("cache").join("cef").join("cef.log").display()
        );
        if let Some(line) = unmigrated {
            tracing::warn!(target: NOTICE, "{line}");
        }
        startup::begin();
        // A hidden start opens no page and draws no frame until it is shown.
        if hidden_start() {
            tracing::info!(target: NOTICE, "hidden: started without a window");
            startup::waive(&[startup::Stage::Browser, startup::Stage::Frame]);
        }
        // A start that never gets its window up ends instead of staying half-started.
        #[cfg(target_os = "linux")]
        startup::watch();
    }
    // 1. Load the CEF framework (macOS: from the app bundle next to the executable).
    #[cfg(target_os = "macos")]
    let _library = {
        let loader = library_loader::LibraryLoader::new(&std::env::current_exe().unwrap(), false);
        assert!(
            loader.load(),
            "failed to load CEF framework; run via `cargo xtask bundle`"
        );
        loader
    };
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    // 2. Install our NSApplication subclass before winit creates NSApp.
    #[cfg(target_os = "macos")]
    mac::install_application();

    // 3. Sub-processes (Linux single-binary mode) exit here; the browser process gets -1.
    let args = Args::new();
    let mut app = ErmineCefApp::new();
    let code = execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    if code >= 0 {
        std::process::exit(code);
    }
    // $VISUAL/$EDITOR/$PATH from the login shell for a Dock launch (`editor.command`).
    process::read_login_env();
    // The encrypted store (history, sessions): its key from the keyring, a plain history
    // or session files moved in. Closed (and said so in the statusbar) when that fails.
    // On a thread, overlapping CEF's start; the history worker and the session restore
    // wait for it (`store::key`). `private::tighten_home` finished with the home
    // directory above (only `cache/` is walked on a thread), so the migration's files
    // (`store.db.migrating`, the backup) never meet a walk of their directory; they are
    // made 0600 themselves.
    // Linux: whether the login keyring is locked, read before anything asks it (a read
    // never prompts); a locked one closes the store and keeps Chromium away from it.
    #[cfg(target_os = "linux")]
    if !test_mock_keychain() {
        secret_service::at_start();
    }
    store::init_in_background();
    let forgot =
        store::forget_chromium_history(&ermine_dir().join("cache").join("cef").join("default"));
    tracing::debug!(
        files = forgot,
        "store: Chromium's own history files deleted"
    );

    // 4. winit event loop with a user-event channel for CEF wake-ups.
    let event_loop = {
        let mut builder = winit::event_loop::EventLoop::<UserEvent>::with_user_event();
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_default_menu(true);
            // Test instances (`ERMINE_TEST_BACKGROUND=1`) never become the active app, so a
            // test never takes the user's typing; RPC-driven checks need no activation. Not
            // activating at launch is not enough: something during CEF's start activates a
            // regular app about 4 s in; an accessory app (no Dock icon) stays behind.
            // A hidden start (`--hidden`) is an accessory app too: no Dock icon, never
            // active, until it is shown (`mac::become_regular`).
            if ermine_core::hidden::first_window(hidden_start(), test_background()).accessory {
                builder.with_activate_ignoring_other_apps(false);
                builder.with_activation_policy(winit::platform::macos::ActivationPolicy::Accessory);
            }
        }
        #[cfg(target_os = "linux")]
        {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_x11();
        }
        match builder.build() {
            Ok(event_loop) => event_loop,
            // No display that answers (`:N` with no server, a refused connection): one
            // plain line and exit 1, never a panic and its backtrace.
            Err(e) => no_window(&e.to_string()),
        }
    };
    PROXY.set(event_loop.create_proxy()).ok();
    // The RPC socket opens before CEF initializes (which takes seconds): requests queue as
    // user events until the loop runs, and a second `ermine URL` finds us right away.
    if let Err(e) = rpc::serve() {
        tracing::warn!("rpc: {e}; scripts and `ermine URL` hand-off are unavailable");
    }

    // 5. Initialize CEF with an external message pump driven by winit.
    #[cfg(target_os = "macos")]
    tracing::info!(
        service = store::SERVICE,
        account = store::cookie_account(&ermine_dir()),
        mock = test_mock_keychain(),
        "cookies: Chromium's key in the Keychain"
    );
    let cache = ermine_dir().join("cache").join("cef");
    std::fs::create_dir_all(&cache).ok();
    // Chromium's profile: `cache/cef`, or for a run with a locked keyring a throwaway one.
    let profile = if in_memory_profile() {
        throwaway_profile()
    } else {
        cache.clone()
    };
    #[allow(unused_mut)]
    let mut settings = Settings {
        external_message_pump: 1,
        // Session cookies are written to disk as Chrome writes them; `cookies.rs` keeps
        // them for a start that restores the session and deletes them at any other.
        persist_session_cookies: early::load().store_cookies as _,
        no_sandbox: !cfg!(feature = "sandbox") as _,
        root_cache_path: CefString::from(profile.to_str().unwrap()),
        cache_path: CefString::from(profile.join("default").to_str().unwrap()),
        // The log stays in the data directory, also for a throwaway profile.
        log_file: CefString::from(cache.join("cef.log").to_str().unwrap()),
        log_severity: LogSeverity::WARNING,
        // macOS: the Keychain item of the cookie key, Ermine's own rather than Chromium's
        // shared "Chromium Safe Storage" (`store::cookie_account`; `ermine store unlock`
        // reads the same item, so one "Always Allow" per build covers the start).
        keychain_service_name: CefString::from(store::SERVICE),
        keychain_account_name: CefString::from(store::cookie_account(&ermine_dir()).as_str()),
        accept_language_list: CefString::from(early::load().accept_languages.as_str()),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        // Resources (icudtl.dat, *.pak, locales/) sit next to the executable after
        // `cargo xtask bundle`; for `cargo run` fall back to the directory cef-dll-sys downloaded.
        let exe_dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let res_dir = if exe_dir.join("icudtl.dat").exists() {
            exe_dir
        } else {
            sys::get_cef_dir().expect("CEF directory (set CEF_PATH or run `cargo xtask bundle`)")
        };
        settings.resources_dir_path = CefString::from(res_dir.to_str().unwrap());
        settings.locales_dir_path = CefString::from(res_dir.join("locales").to_str().unwrap());
    }
    assert_eq!(
        initialize(
            Some(args.as_main_args()),
            Some(&settings),
            Some(&mut app),
            std::ptr::null_mut()
        ),
        1,
        "cef::initialize failed"
    );

    // 6. Run the shell; winit owns the main thread until quit.
    #[cfg(target_os = "linux")]
    quit_on_signals();
    shell::install(shell::Shell::new());
    // The main thread's own watchdog (`hang.rs`): says so in the log when the loop does
    // not come back, inside Chromium's pump or out of it.
    hang::watch();
    event_loop
        .run_app(&mut shell::App)
        .expect("event loop failed");
    // A Chromium that does not finish shutting down (a stalled engine) must not keep the
    // profile locked: `:restart`'s new process waits for this one to end.
    hang::guard_shutdown();

    // Drop the shell (tabs, egui, the window) before CEF goes away and before thread-local
    // destruction: dropping it during TLS teardown panics inside winit/objc2 destructors.
    let quit_started = std::time::Instant::now();
    drop(shell::uninstall());
    rpc::shutdown();
    // Chromium 156's teardown watchdog (`chrome/browser/shutdown_watchdog_mac.cc`) ends the
    // process with status 2 and "Teardown watchdog expired" when its part of `shutdown`
    // takes more than 10 s; these two lines tell such a quit from a slow one of ours. That
    // part waits on Chromium's background threads, here and in the network service, which
    // a busy machine starves: `qos::quitting` boosts them (already done by `Shell::quit`
    // on the usual path; this covers the others).
    tracing::debug!("cef shutdown");
    qos::quitting();
    shutdown();
    if in_memory_profile() {
        let _ = std::fs::remove_dir_all(throwaway_profile());
    }
    tracing::info!(elapsed = ?quit_started.elapsed(), "shut down");
    if startup::fired() {
        std::process::exit(startup::EXIT_STATUS);
    }
}

/// The Chromium profile of a run with a locked keyring (`in_memory_profile`): a fresh
/// directory in the runtime directory (`$XDG_RUNTIME_DIR`, a tmpfs, beside the RPC socket;
/// 0700), one per data directory, emptied at start (a crashed run's) and removed at quit.
/// What Chromium writes there (cookies under its fixed key, the HTTP cache) is gone with
/// the run, and the real profile in `cache/cef` is not opened, so the cookies kept there
/// under the keyring's key stay for the next unlocked start. `cache_path` cannot do this:
/// CEF 156 (Chrome bootstrap) keeps the global profile in `<root_cache_path>/Default`
/// whatever `cache_path` says (verified: an empty `cache_path` still wrote and dropped
/// cookies there).
fn throwaway_profile() -> std::path::PathBuf {
    static DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let hash = ermine_rpc::fnv1a64(ermine_dir().as_os_str().as_encoded_bytes());
        let dir = ermine_rpc::socket_dir().join(format!("profile-{hash:016x}"));
        let _ = std::fs::remove_dir_all(&dir);
        if let Err(e) = make_private_dir(&dir) {
            tracing::warn!("profile: {}: {e}", dir.display());
        }
        tracing::info!(path = %dir.display(), "profile: a throwaway one for this run");
        dir
    })
    .clone()
}

/// How long a quit asked for by a signal may take before the process ends anyway.
#[cfg(target_os = "linux")]
const SIGNAL_QUIT_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Linux: SIGTERM, SIGINT and SIGHUP quit Ermine as `:quit` does (session saved, browsers
/// closed), and end the process [`SIGNAL_QUIT_GRACE`] later if that has not finished, or at
/// once on a second signal. Installed after `cef::initialize`, so it replaces Chromium's
/// handlers, whose quit is a task for the UI thread: a main thread that does not get to
/// CEF's work (a focus fight with the window manager, a wait for the store) never ran it,
/// and Ermine ignored SIGTERM until SIGKILL. The handler only writes the signal's number
/// to a pipe; a thread acts on it.
#[cfg(target_os = "linux")]
fn quit_on_signals() {
    use std::sync::atomic::{AtomicI32, Ordering};
    static PIPE: AtomicI32 = AtomicI32::new(-1);
    extern "C" fn on_signal(sig: libc::c_int) {
        let b = sig as u8;
        // SAFETY: write(2) is async-signal-safe; a full pipe drops the byte, which only
        // matters for a signal that is already being handled.
        unsafe { libc::write(PIPE.load(Ordering::Relaxed), (&b as *const u8).cast(), 1) };
    }
    let mut fds = [0i32; 2];
    // SAFETY: pipe2 fills two descriptors this process owns from here on.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        tracing::warn!(
            "signals: no pipe ({}); Chromium's handlers stay",
            std::io::Error::last_os_error()
        );
        return;
    }
    PIPE.store(fds[1], Ordering::Relaxed);
    let read_end = fds[0];
    let spawned = std::thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            let mut first = true;
            loop {
                let mut b = 0u8;
                // SAFETY: a read into one byte we own, from our pipe.
                let n = unsafe { libc::read(read_end, (&mut b as *mut u8).cast(), 1) };
                if n != 1 {
                    if n < 0
                        && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                    {
                        continue;
                    }
                    return;
                }
                let code = 128 + i32::from(b);
                if !first {
                    tracing::warn!(signal = b, "signals: a second signal; exiting now");
                    // SAFETY: _exit ends the process without running anything else.
                    unsafe { libc::_exit(code) };
                }
                first = false;
                tracing::info!(signal = b, "signals: quitting");
                request_quit();
                let _ = std::thread::Builder::new()
                    .name("signal-quit".into())
                    .spawn(move || {
                        std::thread::sleep(SIGNAL_QUIT_GRACE);
                        tracing::warn!(
                            signal = b,
                            "signals: the quit took longer than {} s; exiting now",
                            SIGNAL_QUIT_GRACE.as_secs()
                        );
                        // SAFETY: as above.
                        unsafe { libc::_exit(code) };
                    });
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("signals: no thread ({e}); Chromium's handlers stay");
        return;
    }
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: a zeroed sigaction with our handler and an empty mask is valid.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as *const () as libc::sighandler_t;
            sa.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    #[test]
    fn home_is_private() {
        let base = std::env::temp_dir().join(format!("ermine-home-test-{}", std::process::id()));
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let fresh = base.join("new").join(".ermine");
        make_private_dir(&fresh).unwrap();
        assert_eq!(mode(&fresh), 0o700);
        let open = base.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        make_private_dir(&open).unwrap();
        assert_eq!(mode(&open), 0o700, "an existing readable home is tightened");
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A scratch home directory for one config-files test.
    fn config_home(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ermine-config-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mtime(p: &std::path::Path) -> std::time::SystemTime {
        std::fs::metadata(p).unwrap().modified().unwrap()
    }

    /// Back-dates `p`, so a later write shows as a newer mtime.
    fn age(p: &std::path::Path) -> std::time::SystemTime {
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(old)
            .unwrap();
        old
    }

    #[test]
    fn config_files_first_start_and_after() {
        let dir = config_home("first");
        let (plugins, bin) = (Path::new("/P"), Path::new("/B"));
        write_config_files(&dir, plugins, bin);
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        assert_eq!(
            read("config.toml"),
            ermine_core::config::config_template("/P", "/B")
        );
        let example = ermine_core::config::config_example("/P", "/B");
        assert_eq!(read("config.example.toml"), example);
        assert_eq!(read("extras.toml"), ermine_core::config::EXTRAS_TEMPLATE);
        for s in ermine_core::settings::SETTINGS {
            assert!(
                example.contains(&format!("# \"{}\" = ", s.name)),
                "{}",
                s.name
            );
        }

        // The same version again: nothing is written, not even the same bytes.
        let config_before = std::fs::read(dir.join("config.toml")).unwrap();
        let old = age(&dir.join("config.example.toml"));
        let old_config = age(&dir.join("config.toml"));
        write_config_files(&dir, plugins, bin);
        assert_eq!(mtime(&dir.join("config.example.toml")), old);
        assert_eq!(mtime(&dir.join("config.toml")), old_config);
        assert_eq!(
            std::fs::read(dir.join("config.toml")).unwrap(),
            config_before
        );

        // An older Ermine's example (or a moved bundle) is replaced.
        std::fs::write(dir.join("config.example.toml"), "# old\n").unwrap();
        write_config_files(&dir, plugins, bin);
        assert_eq!(read("config.example.toml"), example);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn config_files_leave_the_users_config_alone() {
        let dir = config_home("user");
        let mine = "# mine\n\"tabs.show\" = \"always\"\nstartup = []\n\n[bindings.normal]\nx = \"tab-close\"\n";
        std::fs::write(dir.join("config.toml"), mine).unwrap();
        let old = age(&dir.join("config.toml"));
        write_config_files(&dir, Path::new("/P"), Path::new("/B"));
        write_config_files(&dir, Path::new("/P2"), Path::new("/B2"));
        assert_eq!(
            std::fs::read_to_string(dir.join("config.toml")).unwrap(),
            mine
        );
        assert_eq!(mtime(&dir.join("config.toml")), old);
        assert_eq!(
            std::fs::read_to_string(dir.join("config.example.toml")).unwrap(),
            ermine_core::config::config_example("/P2", "/B2")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn config_files_in_an_unwritable_or_missing_dir_are_skipped() {
        let dir = config_home("readonly");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        write_config_files(&dir, Path::new("/P"), Path::new("/B"));
        assert!(!dir.join("config.example.toml").exists());
        assert!(!dir.join("config.toml").exists());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        // A read-only example of an older version stays as it is; the start goes on.
        std::fs::write(dir.join("config.example.toml"), "# old\n").unwrap();
        std::fs::set_permissions(
            dir.join("config.example.toml"),
            std::fs::Permissions::from_mode(0o400),
        )
        .unwrap();
        write_config_files(&dir, Path::new("/P"), Path::new("/B"));
        assert_eq!(
            std::fs::read_to_string(dir.join("config.example.toml")).unwrap(),
            "# old\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
        write_config_files(&dir.join("gone"), Path::new("/P"), Path::new("/B"));
        assert!(!dir.exists());
    }

    #[test]
    fn notices_are_logged_whatever_rust_log_says() {
        assert_eq!(log_filter(None), "error,ermine_notice=info");
        assert_eq!(log_filter(Some("  ")), "error,ermine_notice=info");
        assert_eq!(
            log_filter(Some("ermine=debug")),
            "ermine=debug,ermine_notice=info"
        );
    }

    #[test]
    fn build_date_age() {
        let now = 1_793_253_600; // 2026-10-29T06:00:00Z
        assert_eq!(days_since("2026-10-24", now), Some(5));
        assert_eq!(days_since("2026-10-29", now), Some(0));
        assert_eq!(days_since("2026-09-28", now), Some(31));
        assert_eq!(days_since("1970-01-01", 86_400 * 3), Some(3));
        assert_eq!(days_since("2024-02-29", 1_709_251_200), Some(1)); // 2024-03-01
        assert_eq!(days_since("2026-13-01", now), None);
        assert_eq!(days_since("soon", now), None);
        assert!(days_since(CEF_BUILD_DATE, now).is_some());
    }
}
