//! earwig: watch a local app's connections, traffic, logs, CPU profile
//! and heap.
//!
//! `earwig` with no command opens the window; the subcommands are the
//! scriptable surface (every one takes `--json`), and `earwig stream` is
//! what other programs (Pluck) read.

use earwig::app;
mod cli;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "earwig",
    version,
    about = "Watch a local app's connections, traffic, logs, CPU profile and heap",
    after_help = "With no command, opens the window. Started from a terminal, the window \
                  runs on its own (the prompt comes back; its output goes to window.log \
                  in earwig's folder); --foreground keeps it in the terminal."
)]
struct Cli {
    /// Machine-readable output: JSON for one-shot commands, newline-delimited
    /// JSON events (schema-versioned) for `stream` and `run`.
    #[arg(long, global = true)]
    json: bool,

    /// Keep the window in this terminal (its output here, the prompt back
    /// when it closes) instead of running it on its own.
    #[arg(short = 'f', long)]
    foreground: bool,

    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Clone, Copy, ValueEnum)]
enum UnifiedLogArg {
    Auto,
    Always,
    Never,
}

#[derive(clap::Args, Clone)]
struct StreamOpts {
    /// Stop after this many seconds (default: until the process exits).
    #[arg(long = "for", value_name = "SECS")]
    duration: Option<f64>,
    /// Do not poll connections (also turns off packet capture).
    #[arg(long)]
    no_connections: bool,
    /// Do not capture packets, even when capture is available.
    #[arg(long)]
    no_capture: bool,
    /// Do not read logs.
    #[arg(long)]
    no_logs: bool,
    /// When to follow the macOS unified log.
    #[arg(long, value_enum, default_value = "auto")]
    unified_log: UnifiedLogArg,
    /// Watch only the process itself, not its children.
    #[arg(long)]
    no_children: bool,
    /// Socket poll interval in milliseconds.
    #[arg(long, default_value_t = 500, value_name = "MS")]
    poll_ms: u64,
    /// Show credentials (Authorization, cookies, API keys, secret query
    /// parameters) in decoded traffic and exports instead of
    /// `[redacted, N chars]`.
    #[arg(long)]
    reveal_secrets: bool,
    /// Relay incoming requests: listen on 127.0.0.1:PORT (default: a free
    /// port) and forward to the app's own port, decoding each request in
    /// full. Only requests sent to the tap's address are seen; no sudo.
    #[arg(long, value_name = "PORT", num_args = 0..=1, default_missing_value = "0")]
    tap: Option<u16>,
    /// The app's port the tap relays to (default: its lowest listening
    /// port). For a process that listens on several, e.g. podman's
    /// gvproxy forwarding one port per container. Implies `--tap`.
    #[arg(long, value_name = "PORT")]
    tap_to: Option<u16>,
    #[command(flatten)]
    proxy: ProxyArgs,
}

/// The opt-in HTTPS-decrypting proxy.
#[derive(clap::Args, Clone, Default)]
struct ProxyArgs {
    /// `run` only: start earwig's local HTTPS proxy and give the command
    /// (only it) proxy and CA variables, so its HTTPS requests and
    /// responses are decoded. No system trust is changed. A running
    /// process (`stream`, `export`) cannot be redirected.
    #[arg(long)]
    proxy: bool,
    /// Proxy port on 127.0.0.1 (default: a free one).
    #[arg(long, value_name = "PORT", requires = "proxy")]
    proxy_port: Option<u16>,
    /// Tunnel this host without decrypting (e.g. one that pins its
    /// certificate). `.example.com` also matches subdomains. Repeatable.
    #[arg(long, value_name = "HOST", requires = "proxy")]
    proxy_passthrough: Vec<String>,
    /// Where earwig's local CA lives (default: $EARWIG_CA_DIR, else
    /// ~/.klugutils/data/earwig/ca).
    #[arg(long, value_name = "DIR")]
    ca_dir: Option<std::path::PathBuf>,
}

#[derive(Subcommand)]
enum ProxyAction {
    /// Turn the shared proxy on for your shells: start it in the
    /// background (it keeps running after this command and the terminal
    /// end) unless one runs already. Shells with the integration
    /// (`earwig install --shell-only`) use it from their next prompt.
    On {
        /// Port on 127.0.0.1 (default: a free one).
        #[arg(long, value_name = "PORT")]
        port: Option<u16>,
        /// Tunnel this host without decrypting. Repeatable.
        #[arg(long, value_name = "HOST")]
        passthrough: Vec<String>,
        /// Where earwig's local CA lives.
        #[arg(long, value_name = "DIR")]
        ca_dir: Option<std::path::PathBuf>,
    },
    /// Turn the shared proxy off, whoever runs it (this command's
    /// background proxy, `earwig proxy`, or the window). Shells let go at
    /// their next prompt.
    Off,
    /// Whether the shared proxy is on (exit 0) or off (exit 1), and
    /// whether the shell integration is installed.
    Status,
    /// earwig's local CA: where it is, how to trust it yourself, removal.
    Ca {
        /// Print the CA certificate's path.
        #[arg(long, group = "what")]
        path: bool,
        /// Print (do not run) the commands to trust the CA for your user
        /// account, and to undo that.
        #[arg(long, group = "what")]
        trust_instructions: bool,
        /// Delete the CA's files (certificate, private key, bundle).
        #[arg(long, group = "what")]
        remove: bool,
        /// The CA directory (default: $EARWIG_CA_DIR, else
        /// ~/.klugutils/data/earwig/ca).
        #[arg(long, value_name = "DIR")]
        ca_dir: Option<std::path::PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ShellArg {
    Zsh,
    Bash,
}

impl ShellArg {
    fn shell(self) -> earwig_core::proxy::shell::Shell {
        match self {
            ShellArg::Zsh => earwig_core::proxy::shell::Shell::Zsh,
            ShellArg::Bash => earwig_core::proxy::shell::Shell::Bash,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum RuntimeArg {
    /// Node's inspector when the target is node with it open, else sample.
    Auto,
    /// /usr/bin/sample: native frames.
    Native,
    /// Node's inspector only.
    Node,
}

impl RuntimeArg {
    fn runtime(self) -> earwig_core::Runtime {
        match self {
            RuntimeArg::Auto => earwig_core::Runtime::Auto,
            RuntimeArg::Native => earwig_core::Runtime::Native,
            RuntimeArg::Node => earwig_core::Runtime::Node,
        }
    }
}

/// Profiling while streaming (off by default: the tools pause the target
/// briefly).
#[derive(clap::Args, Clone)]
struct ProfileArgs {
    /// Sample the process's stacks continuously, one profile event per
    /// window (see `--profile-secs`).
    #[arg(long)]
    profile: bool,
    /// Length of each profiling window.
    #[arg(long, default_value_t = 5, value_name = "SECS", requires = "profile")]
    profile_secs: u64,
    /// Which profiler to use.
    #[arg(long, value_enum, default_value = "auto")]
    runtime: RuntimeArg,
    /// Poll the heap (heap + vmmap --summary), one heap_snapshot event per poll.
    #[arg(long)]
    heap: bool,
    /// Seconds between heap polls (at least 1).
    #[arg(long, default_value_t = 10.0, value_name = "SECS", requires = "heap")]
    heap_every: f64,
    /// When done, write the whole session to this JSON file (see
    /// `earwig export`).
    #[arg(long, value_name = "FILE")]
    export: Option<std::path::PathBuf>,
}

/// Launch-only profiling setup.
#[derive(clap::Args, Clone)]
struct LaunchArgs {
    /// Start the program with MallocStackLogging=1 so allocation sites and
    /// leak stacks are recorded (slows the program).
    #[arg(long)]
    malloc_stacks: bool,
    /// Add --inspect=127.0.0.1:0 to NODE_OPTIONS so node opens its
    /// inspector and JavaScript functions can be profiled.
    #[arg(long)]
    node_inspect: bool,
    /// Do not load earwig's helpers into the program: the interposer
    /// (requests on the app's own ports, in Traffic) and the Python agent
    /// (Python functions and memory in Profile). Both are on by default.
    #[arg(long)]
    no_in_process: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open the window (the default).
    Gui {
        /// Keep the window in this terminal instead of running it on its
        /// own.
        #[arg(short = 'f', long)]
        foreground: bool,
    },
    /// Release checks only: the real window driven by SCRIPT (scratch
    /// state only: KLUG_SCRATCH=1 and a scratch EARWIG_STATE_DIR). See
    /// docs/TESTING.md.
    #[command(hide = true)]
    Drive {
        script: std::path::PathBuf,
        /// Where the pictures and drive.log go.
        #[arg(long, value_name = "DIR")]
        out: std::path::PathBuf,
    },
    /// Processes listening on local TCP ports.
    List,
    /// What can be observed on this machine (full or reduced mode), and
    /// how to get what is missing.
    Caps,
    /// What a running process is: executable, arguments, working
    /// directory, where its output goes, resources, listening ports,
    /// runtime, project and git state, environment names.
    Info {
        pid: u32,
        /// Also print environment values (secret-looking ones redacted).
        #[arg(long)]
        env: bool,
        /// With --env: show secret values too.
        #[arg(long, requires = "env")]
        reveal_secrets: bool,
    },
    /// Stop a running program and start it again under earwig (same
    /// executable, arguments, working directory and environment) so its
    /// output is read; then stream like `run`. Shows what will happen and
    /// asks first. Only your own processes.
    Restart {
        pid: u32,
        /// Do not ask for confirmation.
        #[arg(long)]
        yes: bool,
        /// Only show what would happen.
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        opts: StreamOpts,
        #[command(flatten)]
        profile: ProfileArgs,
        #[command(flatten)]
        launch: LaunchArgs,
    },
    /// Let your user capture packets without sudo from now on. The only
    /// command that needs sudo: it creates the access_bpf group, adds you,
    /// and installs a launchd job that makes /dev/bpf* readable by that
    /// group at every boot (as Wireshark's ChmodBPF does).
    ///
    /// It also installs the shell integration (no sudo): a marked block in
    /// ${ZDOTDIR:-$HOME}/.zshrc (and ~/.bashrc when it exists) so every
    /// new shell follows the "HTTPS proxy for my shells" toggle. The block
    /// sources the code of `earwig shell-init <shell> --default-on`, which
    /// this writes to shell-init.zsh / shell-init.bash in earwig's folder:
    /// a new shell starts no process. `--shell-only` does only that,
    /// without sudo; run it again after an upgrade to refresh the file.
    Install {
        /// Print what would be done, and do nothing. Without
        /// `--shell-only`: the script that would run as root (`earwig
        /// install --dry-run | sudo sh` runs it yourself; the shell step is
        /// described on stderr). With `--shell-only`: each rc file, the
        /// exact block that would be written to it, and the code file.
        #[arg(long)]
        dry_run: bool,
        /// Report what is installed and whether capture works; no sudo.
        /// With `--shell-only`, only the shell integration (exit 0 when the
        /// block and its code file are installed and current, 1 when not).
        #[arg(long, conflicts_with = "dry_run")]
        status: bool,
        /// Only the shell integration: no sudo, no packet capture.
        #[arg(long)]
        shell_only: bool,
        /// The shell to install the integration for (zsh, bash);
        /// repeatable. Default: zsh, and bash when ~/.bashrc exists.
        #[arg(long = "shell", value_enum, value_name = "SHELL")]
        shells: Vec<ShellArg>,
        /// Install capture for this user instead of yourself (skips the
        /// shell step, which is per user).
        #[arg(long, value_name = "NAME", conflicts_with = "shell_only")]
        user: Option<String>,
    },
    /// Undo `earwig install`: removes the shell integration block (no
    /// sudo) and the packet-capture setup (sudo).
    Uninstall {
        /// Print what would be done, and do nothing.
        #[arg(long)]
        dry_run: bool,
        /// Only remove the shell integration block (no sudo).
        #[arg(long)]
        shell_only: bool,
    },
    /// Follow a running process: connections, traffic and logs as events.
    /// Always newline-delimited JSON unless output is a terminal and
    /// `--json` is not given.
    Stream {
        pid: u32,
        #[command(flatten)]
        opts: StreamOpts,
        #[command(flatten)]
        profile: ProfileArgs,
    },
    /// Start a command under earwig, capturing its stdout/stderr as parsed
    /// log lines. Exits with the command's exit code.
    Run {
        #[command(flatten)]
        opts: StreamOpts,
        #[command(flatten)]
        profile: ProfileArgs,
        #[command(flatten)]
        launch: LaunchArgs,
        /// The command and its arguments (after `--`).
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Profile a running process: where its time goes (sampled stacks:
    /// per function, per module, call tree), and optionally its heap,
    /// leaks and allocation sites.
    Profile {
        pid: u32,
        /// Sampling window in seconds.
        #[arg(long = "for", default_value_t = 3, value_name = "SECS")]
        duration: u64,
        /// Time between samples in milliseconds.
        #[arg(long, default_value_t = 1, value_name = "MS")]
        interval_ms: u64,
        /// Which profiler to use.
        #[arg(long, value_enum, default_value = "auto")]
        runtime: RuntimeArg,
        /// Do not sample stacks (with --heap, --leaks or --alloc-sites).
        #[arg(long)]
        no_sample: bool,
        /// Take heap snapshots during the window and report growth.
        #[arg(long)]
        heap: bool,
        /// Seconds between heap snapshots.
        #[arg(long, default_value_t = 1.0, value_name = "SECS")]
        heap_every: f64,
        /// Check for leaked memory afterwards (`leaks`).
        #[arg(long)]
        leaks: bool,
        /// Report allocation sites of live memory (needs a process started
        /// with `earwig run --malloc-stacks` or MallocStackLogging=1).
        #[arg(long)]
        alloc_sites: bool,
        /// Functions to list (human output).
        #[arg(long, default_value_t = 15, value_name = "N")]
        top: usize,
        /// Leave the call tree out of the JSON.
        #[arg(long)]
        no_tree: bool,
    },
    /// Follow a process for a while and write everything (connections,
    /// traffic, logs, profiles, heap) to one JSON file that `earwig open`
    /// and the window's Open reload.
    Export {
        pid: u32,
        #[command(flatten)]
        opts: StreamOpts,
        #[command(flatten)]
        profile: ProfileArgs,
        /// Where to write (default: earwig-<name>-<pid>-<time>.json here).
        #[arg(short, long, value_name = "FILE")]
        output: Option<std::path::PathBuf>,
    },
    /// Open the window with a project folder in its run box (its last
    /// command filled in; nothing starts until Enter), or with an
    /// exported session. A path that does not exist opens nothing.
    Open {
        /// A project folder, or an export (`earwig-….json`).
        path: String,
        /// Keep the window in this terminal instead of running it on its
        /// own.
        #[arg(short = 'f', long)]
        foreground: bool,
    },
    /// The AWS calls in an exported session: per service and operation
    /// (calls, errors, throttling, retries, time, bytes, tokens), then each
    /// call with its resource, region, error, attempt and request id.
    #[command(alias = "aws-summary")]
    Aws {
        /// An export (`earwig export`, `--export FILE`, the window's Export).
        file: std::path::PathBuf,
        /// Calls to list after the summary (human output; 0: none).
        #[arg(long, default_value_t = 50, value_name = "N")]
        top: usize,
    },
    /// The window's keys and what you can type into, in the help layout
    /// every klugutils product shares (`--json`: `{"schema":1,
    /// "product":"earwig","keys":[...]}`).
    Keys {
        /// `keys<TAB>what<TAB>topic<TAB>section`, a header line first.
        #[arg(long, conflicts_with = "json")]
        tsv: bool,
        /// Keep the rows holding every word (any case; exit 1 when none do).
        query: Vec<String>,
    },
    /// The window's settings: where `config.toml` is, the value of each
    /// option in effect, and the lines that were ignored (`--json`:
    /// `{"path":..., "exists":..., "options":{...}, "ignored":[...]}`).
    /// Changes nothing; Settings in the window, or an editor, changes it.
    Config {
        /// Print the file earwig writes when there is none (every option
        /// commented out at its default) instead.
        #[arg(long)]
        template: bool,
    },
    /// Print shell code that lets a shell follow the shared proxy. `earwig
    /// install --shell-only` writes `earwig shell-init zsh --default-on`'s
    /// code to a file in earwig's folder and adds a block to your rc file
    /// that sources it; this command itself changes no file. It defines a prompt hook and `earwig-proxy on|off|status`
    /// (a per-shell override; off by default without `--default-on`).
    ShellInit {
        /// The shell: zsh or bash.
        #[arg(value_enum)]
        shell: ShellArg,
        /// Follow the proxy in every new shell without `earwig-proxy on`.
        /// Warning: then every command in every such shell (git, aws,
        /// package managers, ...) is decrypted whenever the proxy runs.
        #[arg(long)]
        default_on: bool,
    },
    /// The shared HTTPS-decrypting proxy for your shells. `earwig proxy
    /// on` / `off` / `status` is the toggle (the same as the window's
    /// "HTTPS proxy for my shells"). Plain `earwig proxy` runs it in the
    /// foreground and streams what goes through it; other programs can be
    /// started with the variables it prints. One runs at a time.
    /// `earwig proxy ca ...` manages the local CA.
    Proxy {
        #[command(subcommand)]
        action: Option<ProxyAction>,
        /// Say whether a shared proxy runs (and where); exit 0 if it does,
        /// 1 if not. Changes nothing.
        #[arg(long, conflicts_with_all = ["stop", "port", "passthrough", "duration", "reveal_secrets"])]
        status: bool,
        /// The same as `earwig proxy off`: turn the shared proxy off,
        /// whoever runs it, or remove a stale state file.
        #[arg(long, conflicts_with_all = ["port", "passthrough", "duration", "reveal_secrets"])]
        stop: bool,
        /// Internal: the background proxy `earwig proxy on` starts (no
        /// output; stops on SIGTERM or a stop request).
        #[arg(long, hide = true)]
        background: bool,
        /// Port on 127.0.0.1 (default: a free one).
        #[arg(long, value_name = "PORT")]
        port: Option<u16>,
        /// Tunnel this host without decrypting. Repeatable.
        #[arg(long, value_name = "HOST")]
        passthrough: Vec<String>,
        /// Stop after this many seconds (default: until interrupted).
        #[arg(long = "for", value_name = "SECS")]
        duration: Option<f64>,
        /// Show credentials instead of redacting them.
        #[arg(long)]
        reveal_secrets: bool,
        /// Where earwig's local CA lives.
        #[arg(long, value_name = "DIR")]
        ca_dir: Option<std::path::PathBuf>,
    },
}

fn main() {
    // Linux: started as the capture helper (the copy `earwig install` gave
    // the raw-socket capability), this binary only reads packets for the
    // earwig that started it, and does nothing else.
    if earwig_core::capture_helper::is_helper_exe() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        std::process::exit(earwig_core::capture_helper::helper_main(&args));
    }
    // While there is one thread: a launcher's pipe (`detach.rs`).
    earwig::detach::take_handed_pipe();
    let cli = Cli::parse();
    // The window only: from a terminal it runs on its own and this
    // process exits here; every other command stays in the terminal.
    let code = match cli.command {
        None => {
            earwig::detach::window(cli.foreground);
            app::run(app::Start::Empty)
        }
        Some(Cmd::Gui { foreground }) => {
            earwig::detach::window(cli.foreground || foreground);
            app::run(app::Start::Empty)
        }
        // Checked before the window: a missing folder opens nothing.
        Some(Cmd::Open { path, foreground }) => match app::Start::from_arg(&path) {
            Ok(start) => {
                earwig::detach::window(cli.foreground || foreground);
                app::run(start)
            }
            Err(e) => {
                eprintln!("earwig: {e}");
                1
            }
        },
        // In this terminal, never detached: its exit code is the result.
        Some(Cmd::Drive { script, out }) => app::drive::run(&script, &out),
        Some(Cmd::Aws { file, top }) => cli::aws_summary(&file, top, cli.json),
        Some(Cmd::List) => cli::list(cli.json),
        Some(Cmd::Caps) => cli::caps(cli.json),
        Some(Cmd::Info {
            pid,
            env,
            reveal_secrets,
        }) => cli::info(pid, env, reveal_secrets, cli.json),
        Some(Cmd::Restart {
            pid,
            yes,
            dry_run,
            opts,
            profile,
            launch,
        }) => cli::restart(pid, yes, dry_run, &opts, &profile, &launch, cli.json),
        Some(Cmd::Install {
            dry_run,
            status,
            shell_only,
            shells,
            user,
        }) => {
            let shells: Vec<_> = shells.into_iter().map(ShellArg::shell).collect();
            if shell_only {
                cli::install_shell(dry_run, status, &shells, cli.json)
            } else {
                cli::install(dry_run, status, user.as_deref(), &shells, cli.json)
            }
        }
        Some(Cmd::Uninstall {
            dry_run,
            shell_only,
        }) => {
            if shell_only {
                cli::uninstall_shell(dry_run, cli.json)
            } else {
                cli::uninstall(dry_run, cli.json)
            }
        }
        Some(Cmd::Stream { pid, opts, profile }) => cli::stream(pid, &opts, &profile, cli.json),
        Some(Cmd::Run {
            opts,
            profile,
            launch,
            command,
        }) => cli::run(&command, &opts, &profile, &launch, cli.json),
        Some(Cmd::Profile {
            pid,
            duration,
            interval_ms,
            runtime,
            no_sample,
            heap,
            heap_every,
            leaks,
            alloc_sites,
            top,
            no_tree,
        }) => cli::profile(
            pid,
            &cli::ProfileCmd {
                duration,
                interval_ms,
                runtime: runtime.runtime(),
                sample: !no_sample,
                heap,
                heap_every,
                leaks,
                alloc_sites,
                top,
                tree: !no_tree,
            },
            cli.json,
        ),
        Some(Cmd::Export {
            pid,
            opts,
            profile,
            output,
        }) => cli::export(pid, &opts, &profile, output, cli.json),
        Some(Cmd::Proxy {
            action:
                Some(ProxyAction::Ca {
                    path,
                    trust_instructions,
                    remove,
                    ca_dir,
                }),
            ..
        }) => cli::proxy_ca(
            ca_dir,
            if remove {
                cli::CaAction::Remove
            } else if trust_instructions {
                cli::CaAction::TrustInstructions
            } else {
                let _ = path;
                cli::CaAction::Path
            },
            cli.json,
        ),
        Some(Cmd::Keys { tsv, query }) => match earwig::keys::out(&query, cli.json, tsv) {
            Some(out) => {
                print!("{out}");
                0
            }
            None => {
                eprintln!("earwig: no key matches {:?}", query.join(" "));
                1
            }
        },
        Some(Cmd::Config { template }) => {
            print!(
                "{}",
                earwig::settings::out(&earwig_core::config::path(), template, cli.json)
            );
            0
        }
        Some(Cmd::ShellInit { shell, default_on }) => {
            cli::shell_init(shell.shell(), default_on, cli.json)
        }
        Some(Cmd::Proxy {
            action:
                Some(ProxyAction::On {
                    port,
                    passthrough,
                    ca_dir,
                }),
            ..
        }) => cli::proxy_on(
            &ProxyArgs {
                proxy: true,
                proxy_port: port,
                proxy_passthrough: passthrough,
                ca_dir,
            },
            cli.json,
        ),
        Some(Cmd::Proxy {
            action: Some(ProxyAction::Off),
            ..
        }) => cli::proxy_off(cli.json),
        Some(Cmd::Proxy {
            action: Some(ProxyAction::Status),
            ..
        }) => cli::proxy_status(cli.json),
        Some(Cmd::Proxy {
            action: None,
            status: true,
            ..
        }) => cli::proxy_status(cli.json),
        Some(Cmd::Proxy {
            action: None,
            stop: true,
            ..
        }) => cli::proxy_off(cli.json),
        Some(Cmd::Proxy {
            action: None,
            port,
            passthrough,
            duration,
            reveal_secrets,
            ca_dir,
            background,
            ..
        }) => cli::proxy(
            &ProxyArgs {
                proxy: true,
                proxy_port: port,
                proxy_passthrough: passthrough,
                ca_dir,
            },
            duration,
            reveal_secrets,
            background,
            cli.json,
        ),
    };
    std::process::exit(code);
}
