mod agent_oneshot;
mod app;
mod ask_cmd;
mod bundle;
mod chat;
mod cli_help;
mod cli_out;
mod client;
mod clipboard_hold;
#[cfg(feature = "tab-cloud")]
mod cloud_cmd;
mod completions;
mod config_cmd;
mod config_hub;
// 8.8.0: the config's paths follow the data dir when it moves (klug migrate).
mod data_move;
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
mod global_help;
#[cfg(test)]
mod glyph_scan;
#[cfg(test)]
mod guide_scan;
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
    // K4 (8.15): a server left running across an upgrade refuses the
    // handshake. Whatever entry point met it, the user gets one plain
    // line and exit 1 - never a color-eyre report.
    let out = run_main();
    if let Err(e) = &out
        && let Some(m) = client::mismatch_of(e)
    {
        use std::io::Write;
        eprintln!("kludge: {m}");
        let _ = std::io::stderr().flush();
        std::process::exit(cli_out::EXIT_FAILED);
    }
    out
}

fn run_main() -> color_eyre::Result<()> {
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
    // The store backup the HTTP tab's Flows `a` (8.9) takes first; a test
    // binary never runs `main`, so its tabs have none.
    #[cfg(feature = "tab-http")]
    kludge_tab_http::flows::install_backup(http_cmd::flows_backup);
    // The whole of `~/.kludge` for the process that serves (the daemon,
    // standalone); the top level for everything else (7.1.1).
    paths::tighten_data_dir(daemon || args.first().map(String::as_str) == Some("--standalone"));
    // Language servers' stderr goes to dap.log only from this binary: a
    // test binary never runs `main`, so its servers write no file (7.1.1).
    kludge_lsp::set_stderr_log(dap_log_path());
    // The DAP trace's default file, likewise only from this binary: a
    // test's `DapManager` keeps its trace in memory unless its `debug`
    // document names a `trace_path`.
    kludge_dap::set_default_trace_path(dap_log_path());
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

/// `dap.log` in the data dir (`~/.klugutils/data/kludge`, before the
/// move `~/.kludge`), else `/tmp/kludge-dap.log` with no home: the
/// language servers' stderr, the DAP trace and a panic's dump.
fn dap_log_path() -> std::path::PathBuf {
    paths::data_dir()
        .map(|d| d.join("dap.log"))
        .unwrap_or_else(|_| std::path::PathBuf::from("/tmp/kludge-dap.log"))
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
    // 8.10.0: a copy outlives its handle on X11 (silent: no display just
    // means copies fail where they are made). 8.10.2: on its own thread,
    // so a display that never answers cannot hang the start.
    clipboard_hold::hold_in_background(|_| {});
    // `ratatui::init` enters raw mode + the alternate screen and
    // installs its restore-on-panic hook. Its `DefaultTerminal` is
    // dropped at once: the session draws through the glyph normalizer,
    // which needs the probe's answer, which needs raw mode first. 8.20.0:
    // before the image probe too (`probe_terminal`).
    drop(ratatui::init());
    // Install our panic hook AFTER ratatui::init() has installed
    // its own. The hook chain runs LIFO on panic — we want ours
    // to fire FIRST so it can short-circuit (skip the terminal
    // restore + color-eyre stderr print) for known-caught panics
    // like async-lsp's `Sender is alive`. If we installed at the
    // top of main, ratatui's hook would already have run restore()
    // before ours got a chance to intervene.
    install_panic_hook();
    let (picker, widths) = probe_terminal(&services.config().explorer.image_protocol);
    // Standalone mode: the session's context *is* the process
    // environment. Under the daemon each client reports its own.
    let ctx = kludge_tab_api::SessionCtx::from_process_env();
    let mut app = App::new_session(services, picker, ctx);
    // `q` quits the program here, not just a session.
    app.set_standalone(true);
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

/// `kludge --help`'s text: the sessions, then every area's verbs
/// ([`cli_help`]).
fn help_text() -> String {
    cli_help::help_text(env!("CARGO_PKG_VERSION"), &tab_choices())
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

    /// Every verb of every `VERBS` table (the completions' and the key
    /// search's source) is in `kludge --help` with its synopsis, the
    /// verbs that have no table are named too, and every `VERBS` table in
    /// the source is one the key search (and so this test) reads.
    #[test]
    fn every_verb_is_in_the_help() {
        let h = super::help_text();
        assert!(h.is_ascii(), "{h}");
        for (area, _, verbs) in crate::help_keys::cli_areas() {
            for (verb, usage) in verbs {
                for line in usage.lines().map(str::trim).filter(|l| l.starts_with("kludge ")) {
                    assert!(h.contains(line), "kludge {area} {verb}: `{line}` not in\n{h}");
                }
            }
        }
        let mut want = vec![
            "kludge server start | stop | status [--json] | restart",
            "kludge debug vscode [dir]",
            "kludge debug --set <name> [--app <app>=<root>:<port>:<adapter>]...",
            "kludge slm dataset",
            "kludge slm eval",
            "kludge slm bench",
            "kludge slm recall",
            "--dry-run] [--json]",
            "kludge fetch-models --llm --from <file>...",
            "kludge completions zsh | bash | fish",
        ];
        #[cfg(feature = "tab-http")]
        want.extend([
            "kludge http import <url> [--preset <PREFIX> | --token -]",
            "kludge http import --curl <cmd|->",
            "kludge http run <collection[/folder]>",
            "kludge http open <path> [--profile p]",
            "kludge http export <collection>",
            "kludge http entries <collection|path>",
            "kludge http hurl <path|collection[/folder]>",
        ]);
        #[cfg(feature = "tab-notes")]
        want.extend(["kludge notes import <dir>", "kludge notes add --title <t>"]);
        #[cfg(feature = "tab-cloud")]
        want.extend([
            "kludge cloud check [profile]",
            "kludge cloud s3 ls",
            "kludge cloud ddb scan <table>",
            "kludge cloud valkey keys",
            "kludge cloud vault ls",
            "kludge cloud valkey list | rm <name>",
            "[--iam [--cache <name>] [--serverless]]",
            "[--db <n>]",
            "kludge cloud valkey add <name> <url>",
        ]);
        for w in want {
            assert!(h.contains(w), "`{w}` not in\n{h}");
        }
        // Every `const VERBS` in the source is an area the loop above read.
        #[cfg(all(feature = "tab-http", feature = "tab-notes", feature = "tab-cloud"))]
        {
            fn walk(dir: &std::path::Path, n: &mut usize) {
                for e in std::fs::read_dir(dir).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, n);
                    } else if p.extension().is_some_and(|x| x == "rs") {
                        let text = std::fs::read_to_string(&p).unwrap_or_default();
                        *n += text
                            .lines()
                            .filter(|l| l.starts_with("pub(crate) const VERBS:"))
                            .count();
                    }
                }
            }
            let mut n = 0;
            walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut n);
            assert_eq!(n, crate::help_keys::cli_areas().len(), "a VERBS table no area reads");
        }
    }

    /// `kludge --help` names every area: the session commands, then one
    /// `<area> - <what>` line per area, verbs under it.
    #[test]
    fn help_names_every_area() {
        let h = super::help_text();
        for a in crate::cli_help::areas() {
            assert!(h.contains(&format!("\n  {} - {}", a.name, a.about)), "{} in\n{h}", a.name);
            assert!(a.missing.is_some() || !a.lines.is_empty(), "{} has no verbs", a.name);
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

/// What kludge asks the terminal before its first frame: the image
/// picker and the glyph widths. **Must run in raw mode** (8.20.0: the
/// client and standalone enter raw mode and the alternate screen first).
///
/// Both probes run only when the terminal answers a status report
/// (`glyph_probe::terminal_answers`). A terminal that answers nothing -
/// a Ply pane before any window shows it (plyd drops every reply), a bare
/// pty - gets the halfblocks picker and no glyph widths at once.
/// `Picker::from_query_stdio` must never run there: its reader thread
/// outlives its 2 s timeout, blocked on stdin, and the first key the user
/// presses later wakes it - it takes that key and puts back the termios
/// it found (cooked, echo on), under kludge's raw mode, so every later
/// key is echoed over the frame (`^[[B^[[A`) and line-buffered away from
/// kludge. In raw mode the termios it finds is raw, so even a reply
/// slower than its timeout costs one key, never the echo.
pub(crate) fn probe_terminal(image_protocol: &str) -> (Picker, kludge_ipc::GlyphWidths) {
    if !glyph_probe::terminal_answers() {
        return (picker_without_probe(image_protocol), Default::default());
    }
    (build_picker(image_protocol), glyph_probe::probe())
}

/// The picker with no probe: halfblocks, or the protocol
/// `[explorer] image_protocol` names.
pub(crate) fn picker_without_probe(image_protocol: &str) -> Picker {
    let mut picker = Picker::halfblocks();
    if let ProbePlan::Probe(Some(p)) = probe_plan(image_protocol) {
        picker.set_protocol_type(p);
    }
    picker
}

/// Build the `ratatui-image` Picker, honoring `[explorer] image_protocol`.
/// Call it through [`probe_terminal`] (raw mode, a terminal that answers).
///
/// Wraps `Picker::from_query_stdio` with DECSC/DECRC + erase-to-end so any
/// bytes the capability query leaks (when the terminal or multiplexer
/// only partially understands the APC framing — Zellij is the recurring
/// offender) get wiped (8.20.0: on the alternate screen, which the first
/// frame clears anyway; before, the probe ran on the primary screen).
/// Without this you see literal `Gi=...,a=q,...AAAA` text.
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
        let log_path = dap_log_path();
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
