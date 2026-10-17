mod agent_oneshot;
mod app;
mod bundle;
mod chat;
mod client;
#[cfg(feature = "tab-cloud")]
mod cloud_cmd;
mod config_cmd;
mod config_hub;
mod db_cmd;
mod debug_cmd;
mod fetch_models;
mod frontend;
mod glyph_probe;
#[cfg(test)]
mod glyph_scan;
mod help;
#[cfg(test)]
mod key_scan;
#[cfg(feature = "tab-http")]
mod http_cmd;
mod index_upgrade;
mod init;
mod keymaps;
mod kg_cmd;
mod mcp;
mod migrate;
mod models_cmd;
#[cfg(feature = "tab-notes")]
mod notes_cmd;
mod palette;
mod paths;
mod process_view;
mod profile_cmd;
mod profile_picker;
mod rules;
mod runtime;
mod search;
mod server;
mod session_switch;
mod sysmon;
mod term;
mod update_check;
mod whichkey;

use std::sync::Arc;

use app::App;
use kludge_storage::{KvStore, SledStore};
use ratatui_image::picker::{Picker, ProtocolType};
use runtime::Runtime;

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    install_tty_signal_ignores();

    // One-shot subcommands run before the TUI starts.
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("migrate-sled") => return run_migrate_sled(&args[1..]),
        Some(word) if migrate::is_migrate_command(word) => return migrate::run_migrate(&args[1..]),
        Some("fetch-models") => {
            let runtime = Runtime::spawn();
            return fetch_models::run(runtime.handle().clone(), &args[1..]);
        }
        Some("init") => {
            let runtime = Runtime::spawn();
            return init::run(runtime.handle().clone(), &args[1..]);
        }
        Some("models") => {
            let runtime = Runtime::spawn();
            return models_cmd::run(runtime.handle().clone(), &args[1..]);
        }
        Some("config") => return config_cmd::run(&args[1..]),
        Some("db") => return db_cmd::run(&args[1..]),
        Some("debug") => return debug_cmd::run(&args[1..]),
        Some("kg") => {
            let runtime = Runtime::spawn();
            return kg_cmd::run(runtime.handle().clone(), &args[1..]);
        }
        Some("mcp") => return mcp::run(&args[1..]),
        // `env` is the pre-v3.11 name: hidden, still accepted (with a note).
        Some(word @ ("profile" | "env")) => return profile_cmd::run(&args[1..], word),
        #[cfg(feature = "tab-http")]
        Some("http") => {
            let runtime = Runtime::spawn();
            return http_cmd::run(runtime.handle().clone(), &args[1..]);
        }
        #[cfg(not(feature = "tab-http"))]
        Some("http") => {
            return Err(color_eyre::eyre::eyre!(
                "this kludge was built without the HTTP tab (feature tab-http)"
            ));
        }
        #[cfg(feature = "tab-notes")]
        Some("notes") => {
            let runtime = Runtime::spawn();
            return notes_cmd::run(runtime.handle().clone(), &args[1..]);
        }
        #[cfg(not(feature = "tab-notes"))]
        Some("notes") => {
            return Err(color_eyre::eyre::eyre!(
                "this kludge was built without the Notes tab (feature tab-notes)"
            ));
        }
        #[cfg(feature = "tab-cloud")]
        Some("cloud") => {
            let runtime = Runtime::spawn();
            return cloud_cmd::run(runtime.handle().clone(), &args[1..]);
        }
        #[cfg(not(feature = "tab-cloud"))]
        Some("cloud") => {
            return Err(color_eyre::eyre::eyre!(
                "this kludge was built without the Cloud tab (feature tab-cloud)"
            ));
        }
        Some("server") => return run_server_cmd(&args[1..]),
        Some("--list") | Some("-l") => {
            return client::run(client::ClientMode::List);
        }
        Some("--attach") | Some("-a") => {
            let Some(id) = args.get(1).and_then(|s| s.parse().ok()) else {
                return Err(color_eyre::eyre::eyre!(
                    "--attach needs a session id (see `kludge --list`)"
                ));
            };
            return client::run(client::ClientMode::Attach(id));
        }
        Some("--end") => {
            let Some(id) = args.get(1).and_then(|s| s.parse().ok()) else {
                return Err(color_eyre::eyre::eyre!(
                    "--end needs a session id (see `kludge --list`)"
                ));
            };
            return client::run(client::ClientMode::End(id));
        }
        Some("--end-detached") => {
            return client::run(client::ClientMode::EndDetached);
        }
        Some("--check-update") => {
            let (config, _) = config_cmd::cli_config()?;
            return match update_check::cli(&config.ui.update_remote) {
                Ok(line) => {
                    println!("{line}");
                    Ok(())
                }
                Err(e) => Err(color_eyre::eyre::eyre!("update check: {e}")),
            };
        }
        Some("--help") | Some("-h") => {
            print_help();
            return Ok(());
        }
        Some("--version") | Some("-V") => {
            println!(":(){{:k|:l|:u|:d|:g|:e&}};: {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        // Default: behave like `emacsclient -a ''` — attach to the
        // server, starting one first if nothing is listening.
        None => return client::run(client::ClientMode::New),
        Some("--standalone") => {}
        Some(other) => {
            return Err(color_eyre::eyre::eyre!(
                "unknown argument {other:?} - try `kludge --help`"
            ));
        }
    }

    run_standalone()
}

/// The original single-process build: one terminal, one `App`, no
/// socket. Kept as an escape hatch and as a debugging aid — it runs
/// the same session loop the daemon does, just against a local tty.
fn run_standalone() -> color_eyre::Result<()> {
    if server::server_running() {
        eprintln!(
            "kludge: warning - a kludge server is already running. Two \
             processes each running their own sessions over one store is \
             exactly what the daemon exists to avoid. Consider plain \
             `kludge` instead."
        );
    }

    // The same startup the daemon runs: the store, then the config store
    // (legacy import + defaults), then `Services`. The picker settings
    // are handed over in-process — there is no Welcome to carry them.
    let services: Arc<app::Services> = server::startup_services()?;
    let picker = build_picker(&services.config().explorer.image_protocol);
    // Standalone mode: the session's context *is* the process
    // environment. Under the daemon each client reports its own.
    let ctx = kludge_tab_api::SessionCtx::from_process_env();
    let mut app = App::new_session(services, picker, ctx);
    // `q` quits the program here, not just a session.
    app.set_standalone(true);
    // `ratatui::init` enters raw mode + the alternate screen and
    // installs its restore-on-panic hook. Its `DefaultTerminal` is
    // dropped at once: the session draws through the glyph normalizer,
    // which needs the probe's answer, which needs raw mode first.
    drop(ratatui::init());
    // Install our panic hook AFTER ratatui::init() has installed
    // its own. The hook chain runs LIFO on panic — we want ours
    // to fire FIRST so it can short-circuit (skip the terminal
    // restore + color-eyre stderr print) for known-caught panics
    // like async-lsp's `Sender is alive`. If we installed at the
    // top of main, ratatui's hook would already have run restore()
    // before ours got a chance to intervene.
    install_panic_hook();
    let widths = glyph_probe::probe();
    let result = ratatui::Terminal::new(kludge_ipc::NormalizingBackend::new(
        ratatui::backend::CrosstermBackend::new(std::io::stdout()),
        widths,
    ))
    .and_then(|mut terminal| {
        let mut fe = frontend::LocalFrontend::new(&mut terminal);
        app.run(&mut fe)
    });
    ratatui::restore();
    result?;
    Ok(())
}

/// `kludge server <start|stop|status|restart>` — and the internal
/// `--daemonize` form the client spawns.
fn run_server_cmd(args: &[String]) -> color_eyre::Result<()> {
    match args.first().map(String::as_str) {
        // Spawned by the client; this process *is* the server.
        Some("--daemonize") => server::serve(),
        Some("start") => {
            if server::server_running() {
                println!("kludge server: already running");
                return Ok(());
            }
            client::ensure_server_running()?;
            client::server_status()
        }
        Some("stop") => client::stop_server(),
        Some("status") | None => client::server_status(),
        Some("restart") => {
            // `stop_server` blocks until the old server is really gone,
            // so the new one can bind the socket cleanly.
            client::stop_server()?;
            client::ensure_server_running()?;
            client::server_status()
        }
        Some(other) => Err(color_eyre::eyre::eyre!(
            "unknown `kludge server` subcommand {other:?} - expected start/stop/status/restart"
        )),
    }
}

fn print_help() {
    eprintln!("{}", help_text());
}

/// `kludge --help`'s text.
fn help_text() -> String {
    format!(
        ":(){{:k|:l|:u|:d|:g|:e&}};: {} - terminal workbench\n\
         \n\
         USAGE:\n  \
             kludge                        Attach a client, starting the server if needed.\n  \
             kludge --list                 List running sessions.\n  \
             kludge --attach <id>          Re-attach to a detached session.\n  \
             kludge --end <id>             End a session for good (closes it, not just detach).\n  \
             kludge --end-detached         End every session with no client attached.\n  \
             kludge --check-update         Ask the install checkout's remote for a newer vX.Y.Z tag now.\n  \
             kludge --standalone           Run single-process, no server (escape hatch).\n  \
             kludge server <cmd>           start | stop | status | restart the daemon.\n  \
             kludge config <cmd>           list | export [doc] | import <doc> <file> | edit [doc] | bundle export|import.\n  \
             kludge profile <cmd>          list | import <name> <file|-> [--http|--env] | export <name> [--http|--env|--all].\n  \
             kludge db <cmd>               list | delete | drop | compact | clear-history | clear-index | vacuum.\n  \
             kludge debug vscode [dir]     Print .vscode/launch.json as [[launch]] TOML for the `debug` document.\n  \
             kludge kg search <query> [--repo <root>] [--k n] [--json]  Hybrid search of the code index.\n  \
             kludge kg symbol <name|path#name> [--repo <root>] [--json]  Where a symbol is declared.\n  \
             kludge kg neighbourhood <text> [--budget <tokens>] [--k n] [--repo <root>] [--json]  A question's context, packed to a budget.\n  \
             kludge kg why <symbol|repo:path#symbol> [--json]  Notes, uses and commits behind a symbol.\n  \
             kludge kg index [<path>|--all] [--reset] [--json]  Index code roots (through the server when one runs).\n  \
             kludge kg roots               The roots `kg index --all` covers.\n  \
             kludge kg hub [<root>|--all] [--json]  A repo's hub: languages, layout, entry points, deps, who depends on it.\n  \
             kludge kg deps [--json]       Every `depends` edge between indexed repos.\n  \
             kludge kg links <repo:path#sym> [--json]  The notes linking to a symbol or file.\n  \
             kludge mcp                    The code index and decision notes as an MCP server on stdio (`kludge mcp --help`: client config).\n  \
             kludge http import <path> [--link]  Import a Bruno folder / Postman v2.1 / OpenAPI 3 into the HTTP tab.\n  \
             kludge http import --curl <cmd|->   Add a curl command as a request (the `curl` collection).\n  \
             kludge notes import <dir> [--category-from-path] [--dry-run]  A folder of markdown into the Notes tab.\n  \
             kludge notes add --title <t> [--template decision] [--link <repo:path#sym>]... [--tag <t>]... [--category <c>] [--body-file <f>|-]  One note (prints its id).\n  \
             kludge cloud check [profile] [--valkey <name>|--all-valkey]  Resolve cloud credentials, probe S3 / DynamoDB / Valkey (read-only).\n  \
             kludge cloud valkey list|rm <name>  The Cloud tab's Valkey connections.\n  \
             kludge cloud valkey add <name> --aws|--manual --host <h> [--port <p>] [--user <u>] [--password-stdin] [--tls|--no-tls] [--timeout <ms>]\n  \
             kludge cloud valkey add <name> <url> [--aws|--manual]  The same from a redis[s]:// url.\n  \
             kludge cloud logout [profile|--all]  Remove stored temporary cloud credentials.\n  \
             kludge migrate-sled [opts]    Copy data from a sled directory into kludge.db.\n  \
             {migrate}\n  \
             kludge fetch-models [opts]    Download the bundled-embedder model from GitHub Releases.\n  \
             kludge init [--force]         Interactive first-run wizard (config overlay + embedding backend).\n  \
             kludge models <list|refresh>  Inspect or refresh the per-agent models[] catalog.\n  \
             kludge --help                 Show this help.\n  \
             kludge --version              Print the binary's release version.\n\
         \n\
         migrate-sled options:\n  \
             --from <path>     Sled directory       (default: ~/.kludge/db)\n  \
             --to   <path>     Database file        (default: ~/.kludge/kludge.db)\n  \
             --dry-run         Report tree counts, don't write.\n  \
             --yes             Skip the interactive confirmation prompt.\n\
         \n\
         Override the database file with KLUDGE_DB_PATH=/path/kludge.db.",
        env!("CARGO_PKG_VERSION"),
        migrate = migrate::help_line(),
    )
}

#[cfg(test)]
mod help_tests {
    /// K3: the help names the MCP server and the two new `kg` commands.
    #[test]
    fn help_lists_mcp_and_the_new_kg_commands() {
        let h = super::help_text();
        for want in [
            "kludge mcp ",
            "kludge kg neighbourhood <text>",
            "kludge kg why <symbol",
        ] {
            assert!(h.contains(want), "{want} in\n{h}");
        }
    }
}

fn run_migrate_sled(args: &[String]) -> color_eyre::Result<()> {
    let mut from: Option<std::path::PathBuf> = None;
    let mut to: Option<std::path::PathBuf> = None;
    let mut dry_run = false;
    let mut assume_yes = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => {
                dry_run = true;
                i += 1;
            }
            "--yes" | "-y" => {
                assume_yes = true;
                i += 1;
            }
            "--from" if i + 1 < args.len() => {
                from = Some(std::path::PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--to" if i + 1 < args.len() => {
                to = Some(std::path::PathBuf::from(&args[i + 1]));
                i += 2;
            }
            other => {
                return Err(color_eyre::eyre::eyre!(
                    "migrate-sled: unknown arg {other:?}"
                ));
            }
        }
    }

    let home = dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
    let from = from.unwrap_or_else(|| home.join(".kludge").join("db"));
    let to = to.unwrap_or_else(kludge_storage::default_db_path);

    eprintln!(
        "migrate-sled: from {} -> to {}",
        from.display(),
        to.display()
    );
    if dry_run {
        eprintln!("(dry run - no writes will happen)");
    }

    if !from.exists() {
        return Err(color_eyre::eyre::eyre!(
            "source sled dir does not exist: {}",
            from.display()
        ));
    }

    let sled = SledStore::open_at(from.clone())
        .map_err(|e| color_eyre::eyre::eyre!("open sled: {e}"))?;
    let tables = sled.tables().map_err(|e| color_eyre::eyre::eyre!(e))?;
    let mut total_keys: usize = 0;
    for t in &tables {
        let n = sled.len(t).unwrap_or(0);
        eprintln!("  - {t:<40} {n} keys");
        total_keys += n;
    }
    eprintln!("-> {} tables | {total_keys} total keys", tables.len());

    if dry_run {
        return Ok(());
    }

    if !assume_yes {
        eprint!("Proceed with copy to {}? [y/N] ", to.display());
        use std::io::Write;
        let _ = std::io::stderr().flush();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            eprintln!("aborted.");
            return Ok(());
        }
    }

    let db = kludge_storage::SqliteStore::open(to.clone())
        .map_err(|e| color_eyre::eyre::eyre!("open {}: {e}", to.display()))?;
    let mut copied = 0usize;
    for t in &tables {
        let rows = sled
            .iter(t, 0, usize::MAX)
            .map_err(|e| color_eyre::eyre::eyre!("iter {t}: {e}"))?;
        db.put_many(t, &rows)
            .map_err(|e| color_eyre::eyre::eyre!("put {t}: {e}"))?;
        copied += rows.len();
        eprintln!("  - {t}: {} keys", rows.len());
    }
    eprintln!("done - {copied} rows copied into {}", to.display());
    Ok(())
}

/// Restore the terminal on panic so the user isn't left with a broken
/// alt-screen / raw-mode tty. Always called *before* the panic message
/// is printed, so the message lands on a sane terminal.
///
/// Also dumps the panic into `~/.kludge/dap.log` with a `[PANIC]`
/// prefix — that's the only way to capture panics from background
/// tokio tasks / DAP actor threads, where `catch_unwind` at the call
/// site can't reach. Once the half-screen-terminal bug is solved
/// this extra logging can come back out.
/// Ignore SIGTTOU / SIGTTIN so the kernel never suspends us for
/// writing to or reading from the terminal while we're in a
/// background process group.
///
/// Why this is needed: kludge is a TUI — we always want to write to
/// the controlling tty regardless of foreground/background state.
/// In some shell + multiplexer combinations (zsh-inside-zellij was
/// the symptom that triggered this fix) the shell forks kludge into
/// its own process group but doesn't `tcsetpgrp` to make kludge the
/// terminal foreground. The kernel then sees every render call as
/// "background process writing to tty" → SIGTTOU → SIGSTOP. From
/// the user's perspective kludge "dies": render frozen, no key
/// events arriving, no panic, no stderr. The `T` state is the
/// smoking gun in `ps`.
///
/// Ignoring SIGTTOU is the standard fix for terminal apps in this
/// situation. SIGTTIN gets the same treatment for symmetry.
/// SIGTSTP is intentionally left alone so explicit Ctrl-Z still
/// works.
#[cfg(unix)]
fn install_tty_signal_ignores() {
    unsafe {
        libc::signal(libc::SIGTTOU, libc::SIG_IGN);
        libc::signal(libc::SIGTTIN, libc::SIG_IGN);
    }
}

#[cfg(not(unix))]
fn install_tty_signal_ignores() {}

/// Build the `ratatui-image` Picker, honoring `[explorer] image_protocol`.
///
/// Wraps `Picker::from_query_stdio` with DECSC/DECRC + erase-to-end so any
/// bytes the capability query leaks (when the terminal or multiplexer
/// only partially understands the APC framing — Zellij is the recurring
/// offender) get wiped from the primary scrollback before kludge enters
/// the alternate screen. Without this you see literal
/// `Gi=...,a=q,...AAAA` text on shell exit.
///
/// An explicit `"halfblocks"` setting skips the probe entirely (no
/// stdout writes, no leak risk). Other explicit values run the probe
/// (to capture font-size) then force the requested protocol — useful
/// inside Zellij + a kitty-capable terminal where detection misfires.
pub(crate) fn build_picker(image_protocol: &str) -> Picker {
    use std::io::{self, Write};

    let force = match probe_plan(image_protocol) {
        ProbePlan::Skip => return Picker::halfblocks(),
        ProbePlan::Probe(force) => force,
    };

    let mut stdout = io::stdout();
    let _ = stdout.write_all(b"\x1b7");
    let _ = stdout.flush();
    let mut picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
    let _ = stdout.write_all(b"\x1b8\x1b[J");
    let _ = stdout.flush();

    if let Some(p) = force {
        picker.set_protocol_type(p);
    }
    picker
}

/// What `[explorer] image_protocol` asks of the picker probe.
#[derive(Debug, PartialEq)]
pub(crate) enum ProbePlan {
    /// `halfblocks`: never touch the tty.
    Skip,
    /// Probe (for the font size), then force this protocol if `Some`.
    /// `auto`, empty and unknown values keep what was detected.
    Probe(Option<ProtocolType>),
}

/// The pure half of [`build_picker`].
pub(crate) fn probe_plan(image_protocol: &str) -> ProbePlan {
    match image_protocol.trim().to_ascii_lowercase().as_str() {
        "halfblocks" => ProbePlan::Skip,
        "kitty" => ProbePlan::Probe(Some(ProtocolType::Kitty)),
        "sixel" => ProbePlan::Probe(Some(ProtocolType::Sixel)),
        "iterm2" | "iterm" => ProbePlan::Probe(Some(ProtocolType::Iterm2)),
        _ => ProbePlan::Probe(None),
    }
}

fn install_panic_hook() {
    let original = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Detect panics that we've already wrapped in catch_unwind at
        // the call site, so we know they won't actually take down the
        // process. For those: log to dap.log and leave the terminal
        // alone — restoring the alt-screen + raw-mode here would
        // leave kludge alive but invisible (rendering to a screen
        // that's no longer active). The catch_unwind site cleans up
        // its own state; we just don't want the hook to run the
        // usual "process is about to die" cleanup.
        //
        // Currently the only known case is async-lsp 0.2.4 which
        // panics with `Sender is alive` whenever an LSP server
        // child exits during MainLoop teardown. typescript-language-
        // server flakiness on nvm-managed node is the canary.
        let loc_file = info.location().map(|l| l.file().to_string());
        let suppress_terminal_restore = loc_file
            .as_deref()
            .map(|p| p.contains("async-lsp"))
            .unwrap_or(false);

        // Best-effort dump to dap.log first — we want this in the
        // file even if the terminal restore below fails.
        let log_path = dirs::home_dir()
            .map(|h| h.join(".kludge").join("dap.log"))
            .unwrap_or_else(|| std::path::PathBuf::from("/tmp/kludge-dap.log"));
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            use std::io::Write;
            let thread = std::thread::current();
            let thread_name = thread.name().unwrap_or("<unnamed>");
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<no location>".into());
            let payload = if let Some(s) = info.payload().downcast_ref::<&'static str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "<opaque panic payload>".to_string()
            };
            let tag = if suppress_terminal_restore {
                "[PANIC caught]"
            } else {
                "[PANIC]"
            };
            let _ = writeln!(
                f,
                "{tag} thread={thread_name} at {loc}: {payload}"
            );
        }

        if suppress_terminal_restore {
            // catch_unwind at the call site will handle this; kludge
            // continues running. Do NOT restore the terminal, do NOT
            // call the original (color_eyre) hook — that would print
            // the panic to stderr where the user sees it overlaying
            // the live TUI.
            return;
        }

        let _ = crossterm::terminal::disable_raw_mode();
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::terminal::LeaveAlternateScreen
        );
        original(info);
    }));
}
