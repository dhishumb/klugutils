mod agent_oneshot;
mod app;
mod ask_cmd;
mod bundle;
mod chat;
mod cli_out;
mod client;
#[cfg(feature = "tab-cloud")]
mod cloud_cmd;
mod completions;
mod config_cmd;
mod config_hub;
mod db_cmd;
#[cfg(unix)]
mod key_handoff;
mod server_log;
mod stdin_query;
mod db_recovery;
mod db_transfer;
mod debug_cmd;
mod edit_args;
mod embeddings_cmd;
mod fetch_models;
mod frontend;
mod glyph_probe;
#[cfg(test)]
mod glyph_scan;
mod help;
mod help_corpus;
mod help_keys;
#[cfg(test)]
mod key_scan;
#[cfg(feature = "tab-http")]
mod http_cmd;
mod index_queue;
mod index_upgrade;
mod init;
mod keymaps;
mod keys_cmd;
mod kg_cmd;
mod legacy_store;
mod models_cmd;
#[cfg(feature = "tab-notes")]
mod notes_cmd;
mod palette;
mod paths;
mod process_view;
mod profile_cmd;
mod profile_picker;
mod reembed;
mod rules;
mod runtime;
mod search;
mod server;
mod session_switch;
mod slm_cmd;
mod store_key;
mod sysmon;
mod tab_open;
mod term;
mod update_check;
#[cfg(feature = "tab-cloud")]
mod valkey_reader;
mod whichkey;

use std::sync::Arc;

use app::App;
use ratatui_image::picker::{Picker, ProtocolType};
use runtime::Runtime;

fn main() -> color_eyre::Result<()> {
    // 7.0: kludge's own files are owner-only by explicit modes and the
    // start's `tighten_data_dir`, not by a process umask: a umask would be
    // inherited by every child (the inline shell, git, `!sh`, builds) and
    // make the files they create in the user's repos 0600.
    let args: Vec<String> = std::env::args().skip(1).collect();
    // 7.1: the daemon's stdout / stderr go through the stamper (every
    // server.log line dated, ANSI dropped), and a panic leaves a stamped
    // error record first.
    let daemon = args.first().map(String::as_str) == Some("server")
        && args.get(1).map(String::as_str) == Some("--daemonize");
    if daemon {
        server_log::install_stamper();
    }
    // Colour only to a terminal (the daemon's stderr is its log).
    {
        use std::io::IsTerminal;
        if std::io::stderr().is_terminal() {
            color_eyre::install()?;
        } else {
            color_eyre::config::HookBuilder::default()
                .theme(color_eyre::config::Theme::new())
                .install()?;
        }
    }
    if daemon {
        server_log::install_panic_hook();
    }
    install_tty_signal_ignores();

    // One-shot subcommands run before the TUI starts.
    let kl = invoked_as_kl(&std::env::args().next().unwrap_or_default());
    // The store's key (the Keychain, or the daemon's handed key - 7.1),
    // the prompt policy, and the data dir's modes.
    #[cfg(unix)]
    let handed = if daemon {
        key_handoff::daemon_key(&args, &kludge_storage::default_db_path())
    } else {
        None
    };
    #[cfg(not(unix))]
    let handed = None;
    store_key::install(
        args.first().map(String::as_str) != Some("__complete"),
        daemon,
        handed,
    );
    // The whole of `~/.kludge` for the process that serves (the daemon,
    // standalone); the top level for everything else (7.1.1).
    paths::tighten_data_dir(daemon || args.first().map(String::as_str) == Some("--standalone"));
    // Language servers' stderr goes to dap.log only from this binary: a
    // test binary never runs `main`, so its servers write no file (7.1.1).
    kludge_lsp::set_stderr_log(
        dirs::home_dir()
            .map(|h| h.join(".kludge").join("dap.log"))
            .unwrap_or_else(|| std::path::PathBuf::from("/tmp/kludge-dap.log")),
    );
    // The DAP trace's default file, likewise only from this binary: a
    // test's `DapManager` keeps its trace in memory unless its `debug`
    // document names a `trace_path`.
    kludge_dap::set_default_trace_path(
        dirs::home_dir()
            .map(|h| h.join(".kludge").join("dap.log"))
            .unwrap_or_else(|| std::path::PathBuf::from("/tmp/kludge-dap.log")),
    );
    // Language servers run at the background class (macOS `taskpolicy
    // -c utility`), behind the frame path; `KLUDGE_QOS=off` keeps them
    // at the default (8.2).
    kludge_lsp::set_background_qos(kludge_tab_api::qos::enabled());
    // `kl <tab>`: one argument that names a tab wins over a subcommand
    // (`kl notes` is the Notes tab; `kludge notes` the subcommand), but a
    // file of that name here is edited. `kludge <file>[:line[:col]] ...`
    // is an edit session. Anything else is the dispatch below. The cwd is
    // this (client) process's: the server's would be wrong.
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    match edit_args::parse_invocation(&args, kl, &cwd, &edit_args::disk_kind) {
        Ok(edit_args::Invocation::Tab(tab)) => {
            return open_tab_session(tab_open::TabOpen::plain(tab));
        }
        Ok(edit_args::Invocation::Edit(targets)) => {
            return exit_with(client::run(client::ClientMode::Edit(targets)));
        }
        Ok(edit_args::Invocation::Dispatch) => {}
        Err(msg) => return Err(color_eyre::eyre::eyre!("{msg}")),
    }
    match args.first().map(String::as_str) {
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
        Some("keys") => {
            let runtime = Runtime::spawn();
            return keys_cmd::run(runtime.handle().clone(), &args[1..]);
        }
        Some("ask") => {
            let runtime = Runtime::spawn();
            return ask_cmd::run(runtime.handle().clone(), &args[1..]);
        }
        Some("slm") => {
            let runtime = Runtime::spawn();
            return slm_cmd::run(runtime.handle().clone(), &args[1..]);
        }
        Some("embeddings") => {
            let runtime = Runtime::spawn();
            return embeddings_cmd::run(runtime.handle().clone(), &args[1..]);
        }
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
        Some("completions") => return completions::script_cmd(&args[1..]),
        // Hidden: what the completion scripts call.
        Some("__complete") => return completions::complete_cmd(kl, &args[1..]),
        Some("--list") | Some("-l") => {
            return exit_with(client::run(client::ClientMode::List));
        }
        Some("--attach") | Some("-a") => {
            let Some(id) = args.get(1).and_then(|s| s.parse().ok()) else {
                return Err(color_eyre::eyre::eyre!(
                    "--attach needs a session id (see `kludge --list`)"
                ));
            };
            return exit_with(client::run(client::ClientMode::Attach(id)));
        }
        Some("--end") => {
            let Some(id) = args.get(1).and_then(|s| s.parse().ok()) else {
                return Err(color_eyre::eyre::eyre!(
                    "--end needs a session id (see `kludge --list`)"
                ));
            };
            return exit_with(client::run(client::ClientMode::End(id)));
        }
        Some("--end-detached") => {
            return exit_with(client::run(client::ClientMode::EndDetached));
        }
        Some("--tab") | Some("-t") => {
            // A usage error is one line, exit 2.
            return match tab_open::parse_tab(&args[1..]) {
                Ok(open) => open_tab_session(open),
                Err(line) => {
                    eprintln!("kludge: {line}");
                    cli_out::exit(cli_out::EXIT_USAGE)
                }
            };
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
        None => return exit_with(client::run(client::ClientMode::New)),
        Some("--standalone") => {}
        Some(other) => {
            return Err(color_eyre::eyre::eyre!(
                "{}",
                unknown_arg_message(other, kl)
            ));
        }
    }

    run_standalone()
}

/// Whether the binary was started under its second name, `kl` (the
/// symlink `scripts/install.sh` makes): `argv[0]`'s file name.
fn invoked_as_kl(argv0: &str) -> bool {
    std::path::Path::new(argv0)
        .file_name()
        .is_some_and(|n| n == "kl")
}

/// A new session with the tab `open.key` (a `[ui] tabs` name) in front:
/// `ClientMsg::OpenTab` with the key, which `TabSlot::answers_to`
/// matches, and its targets (`--request` / `--profile`). A tab this
/// build lacks is an error, not a silent Editor.
fn open_tab_session(open: tab_open::TabOpen) -> color_eyre::Result<()> {
    let key = open.key;
    if !app::tab_in_build(key) {
        return Err(color_eyre::eyre::eyre!(
            "this kludge was built without the {key} tab - one of {}",
            tab_choices()
        ));
    }
    let targets = open.targets();
    exit_with(client::run(client::ClientMode::NewWithTab(
        key.to_string(),
        targets,
    )))
}

/// A session's exit code as this process's: 0 returns (the normal
/// teardown), anything else exits with it once stdout / stderr are
/// flushed (`:cq` in an edit session: 1, so a commit waiting on the
/// editor aborts).
fn exit_with(code: color_eyre::Result<i32>) -> color_eyre::Result<()> {
    let code = code?;
    if code != 0 {
        use std::io::Write;
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        std::process::exit(code);
    }
    Ok(())
}

/// The tabs `kl <tab>` / `--tab` take, in the default tab order:
/// `e editor, g git, h http, ...` (only the ones this build has).
fn tab_choices() -> String {
    kludge_config::DEFAULT_TABS
        .iter()
        .filter(|key| app::tab_in_build(key))
        .filter_map(|key| {
            kludge_tab_api::TAB_LEADER_TREE
                .iter()
                .find(|(_, k)| k == key)
                .map(|(letter, k)| format!("{letter} {k}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn unknown_tab_message(arg: &str) -> String {
    format!("unknown tab {arg:?} - one of {}", tab_choices())
}

fn unknown_arg_message(arg: &str, kl: bool) -> String {
    if kl {
        format!(
            "unknown argument {arg:?} - try `kludge --help` (kl <tab>: {})",
            tab_choices()
        )
    } else {
        format!("unknown argument {arg:?} - try `kludge --help`")
    }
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
    exit_with(Ok(app.exit_code()))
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
        Some("status") => client::server_status_cmd(&args[1..]),
        None => client::server_status(),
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
             kludge --tab <tab>            The same, the new session on that tab (-t; {tabs}).\n  \
             kludge <file>[:line[:col]] ...   Edit the files in a new session; exits when the last one closes (use as $EDITOR).\n  \
             \x20                             `:cq` exits 1; `+LINE <file>` works too; a new file needs a `/` or `.` in its path.\n  \
             kl [tab]                      `kludge` under a second name: `kl` attaches, `kl e` / `kl http` land on that tab.\n  \
             \x20                             Under `kl` one argument that names a tab wins: `kl notes` is the Notes tab,\n  \
             \x20                             `kludge notes` the subcommand; anything else is `kludge`'s (`kl --list`).\n  \
             \x20                             A file of that name in the current directory wins over the tab: it is edited.\n  \
             kludge --tab http --request <path> [--profile <p>]\n  \
             \x20                             The HTTP tab with saved request <path> (collection/folder/name) open\n  \
             \x20                             (`kl http open <path>`); --profile pins its HTTP profile. Nothing is sent.\n  \
             kludge --list                 List running sessions.\n  \
             kludge --attach <id>          Re-attach to a detached session.\n  \
             kludge --end <id>             End a session for good (closes it, not just detach).\n  \
             kludge --end-detached         End every session with no client attached.\n  \
             kludge --check-update         Ask the install checkout's remote for a newer vX.Y.Z tag now.\n  \
             kludge --standalone           Run single-process, no server (escape hatch).\n  \
             kludge server <cmd>           start | stop | status | restart the daemon.\n  \
             kludge config <cmd>           list | export [doc] | import <doc> <file> | edit [doc] | bundle export|import.\n  \
             kludge profile <cmd>          list | show <name> [--reveal] | set <name> <KEY> (value on stdin) | unset <name> <KEY>...\n                                   | import <name> <file|-> [--http|--env] | export <name> [--http|--env|--all].\n  \
             kludge db <cmd>               list | rows | get | delete | drop | compact | clear-history | clear-index | vacuum\n                                   | export | import | backup | seal | recover | unlock (`kludge db --help`).\n  \
             kludge debug vscode [dir]     Print .vscode/launch.json as [[launch]] TOML for the `debug` document.\n  \
             kludge kg search <query|-> [--repo <root>] [--k n] [--json]  Hybrid search of the code index (- : the query on stdin).\n  \
             kludge kg symbol <name|path#name|-> [--repo <root>] [--json]  Where a symbol is declared.\n  \
             kludge kg neighbourhood <text> [--budget <tokens>] [--k n] [--repo <root>] [--json]  A question's context, packed to a budget.\n  \
             kludge kg why <symbol|repo:path#symbol> [--json]  Notes, uses and commits behind a symbol.\n  \
             kludge kg index [<path>|--all] [--reset] [--json]  Index code roots (through the server when one runs).\n  \
             kludge kg roots               The roots `kg index --all` covers.\n  \
             kludge kg hub [<root>|--all] [--json]  A repo's hub: languages, layout, entry points, deps, who depends on it.\n  \
             kludge kg deps [--json]       Every `depends` edge between indexed repos.\n  \
             kludge kg links <repo:path#sym> [--json]  The notes linking to a symbol or file.\n  \
             kludge kg show <name|repo:path#sym> [--notes] [--json]  A symbol's source (its indexed lines), the linking notes.\n  \
             kludge keys <query|-> [--tab <t>] [-n 8] [--json]  Find a keybinding or command by what it does (no model).\n  \
             kludge ask <question|-> [--agent <name>] [--profile <p>] [--repo <root>] [--k n] [--budget <tokens>] [--json]\n  \
             \x20                             A one-shot answer from the store (code, notes, HTTP history; secrets masked).\n  \
             kludge http import <path> [--link]  Import a Bruno folder / Postman v2.1 / OpenAPI 3 into the HTTP tab.\n  \
             kludge http import --curl <cmd|->   Add a curl command as a request (the `curl` collection).\n  \
             kludge http run <collection[/folder]> [opts]  Run requests headless, as the tab's runner does.\n  \
             kludge http ls|show|send|token|presets|curl|code|history|providers ...  Quick access (`kl http ls`; see `kludge http --help`).\n  \
             kludge notes import <dir> [--category-from-path] [--dry-run]  A folder of markdown into the Notes tab.\n  \
             kludge notes ls|show|search|daily|links ...  Quick access, read-only (`kl notes ls`; see `kludge notes --help`).\n  \
             kludge notes add --title <t> [--template decision] [--link <repo:path#sym>]... [--tag <t>]... [--category <c>] [--body-file <f>|-]  One note (prints its id).\n  \
             kludge cloud check [profile] [--valkey <name>|--all-valkey]  Resolve cloud credentials, probe S3 / DynamoDB / Valkey (read-only).\n  \
             kludge cloud valkey list|rm <name>  The Cloud tab's Valkey connections.\n  \
             kludge cloud valkey add <name> --aws|--manual --host <h> [--port <p>] [--user <u>] [--password-stdin] [--tls|--no-tls] [--timeout <ms>]\n  \
             kludge cloud valkey add <name> <url> [--aws|--manual]  The same from a redis[s]:// url.\n  \
             kludge cloud login [profile] [--vault] [--json]  Resolve the credentials only (stored set or the login; no AWS call).\n  \
             kludge cloud logout [profile|--all]  Remove stored temporary cloud credentials.\n  \
             kludge completions zsh|bash|fish  A completion script for kludge and kl: source <(kludge completions zsh).\n  \
             kludge fetch-models [opts]    Download the bundled-embedder model from GitHub Releases.\n  \
             kludge embeddings check [--json]  Probe the embedder; compare every vector table with it (exit 1 + the fix).\n  \
             kludge fetch-models --llm [--from <file>...]  The local model: download it, or install it from files on disk.\n  \
             kludge init [--force]         Interactive first-run wizard (config overlay + embedding backend).\n  \
             kludge models <list|refresh>  Inspect or refresh the per-agent models[] catalog.\n  \
             kludge --help                 Show this help.\n  \
             kludge --version              Print the binary's release version.\n\
         \n\
         Override the database file with KLUDGE_DB_PATH=/path/kludge.db.",
        env!("CARGO_PKG_VERSION"),
        tabs = tab_choices(),
    )
}

#[cfg(test)]
mod help_tests {
    /// `kludge ask` is in the help.
    #[test]
    fn help_lists_ask() {
        let h = super::help_text();
        assert!(h.contains("  kludge ask <question|-> [--agent <name>]"), "{h}");
    }

    /// K3: the help names the two new `kg` commands.
    #[test]
    fn help_lists_the_new_kg_commands() {
        let h = super::help_text();
        for want in ["kludge kg neighbourhood <text>", "kludge kg why <symbol"] {
            assert!(h.contains(want), "{want} in\n{h}");
        }
    }

    /// `kl [tab]` and `--tab`: the help names both, in ASCII, with the
    /// continuation lines under the description column.
    #[test]
    fn help_lists_kl_and_the_tab_flag() {
        let h = super::help_text();
        for want in [
            "  kl [tab]  ",
            "  kludge --tab <tab>  ",
            "`kl notes` is the Notes tab",
        ] {
            assert!(h.contains(want), "{want} in\n{h}");
        }
        for line in h.lines().filter(|l| l.contains("kl")) {
            assert!(line.is_ascii(), "{line}");
        }
        // The continuation lines line up under the descriptions.
        let col = |l: &str| l.find("The same").or_else(|| l.find("Under `kl`"));
        let lines: Vec<&str> = h.lines().collect();
        let tab = lines.iter().find(|l| l.contains("--tab <tab>")).unwrap();
        let under = lines.iter().find(|l| l.contains("Under `kl`")).unwrap();
        assert_eq!(col(tab), col(under), "\n{tab}\n{under}");
    }

    /// `kludge <file>`: the help names the form next to `--tab`, and how
    /// `kl <tab>` and a file of that name are told apart.
    #[test]
    fn help_names_the_edit_form() {
        let h = super::help_text();
        for want in [
            "  kludge <file>[:line[:col]] ...   Edit the files in a new session; exits when the last one closes (use as $EDITOR).",
            "A file of that name in the current directory wins over the tab",
        ] {
            assert!(h.contains(want), "{want} in\n{h}");
        }
        let lines: Vec<&str> = h.lines().collect();
        let tab = lines
            .iter()
            .position(|l| l.contains("kludge --tab <tab>"))
            .unwrap();
        assert!(
            lines[tab + 1].contains("kludge <file>"),
            "right after --tab"
        );
    }

    #[test]
    fn invoked_as_kl_reads_the_file_name() {
        assert!(super::invoked_as_kl("/usr/local/bin/kl"));
        assert!(super::invoked_as_kl("kl"));
        assert!(super::invoked_as_kl("./kl"));
        for not in ["kludge", "/x/kludge", "/x/klx", "", "/x/kl/kludge"] {
            assert!(!super::invoked_as_kl(not), "{not}");
        }
    }

    /// The error lines a mistyped tab gets.
    #[cfg(all(
        feature = "tab-http",
        feature = "tab-cloud",
        feature = "tab-notes",
        feature = "tab-settings"
    ))]
    #[test]
    fn a_bad_tab_names_the_choices() {
        let all = "e editor, g git, h http, c cloud, n notes, s settings, f files";
        assert_eq!(super::tab_choices(), all);
        assert_eq!(
            super::unknown_tab_message("zz"),
            format!("unknown tab \"zz\" - one of {all}")
        );
        assert_eq!(
            super::unknown_arg_message("zz", true),
            format!("unknown argument \"zz\" - try `kludge --help` (kl <tab>: {all})")
        );
        assert_eq!(
            super::unknown_arg_message("zz", false),
            "unknown argument \"zz\" - try `kludge --help`"
        );
    }

    /// A slim build lists only its tabs and refuses an addon tab.
    #[cfg(not(feature = "tab-http"))]
    #[test]
    fn a_slim_build_refuses_an_addon_tab() {
        assert!(!super::tab_choices().contains("http"));
        let e = super::open_tab_session(super::tab_open::TabOpen::plain("http"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("built without the http tab"), "{e}");
    }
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
        {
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
            // 7.1: a stamped error record (kept a day by the trim), `0600`,
            // under the log writers' lock.
            let _ = kludge_log::append(
                &log_path,
                &kludge_log::line(
                    std::time::SystemTime::now(),
                    kludge_log::Level::Error,
                    &format!("{tag} panic: {payload} at {loc} (thread {thread_name})"),
                ),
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
