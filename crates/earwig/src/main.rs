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
    after_help = "With no command, opens the window."
)]
struct Cli {
    /// Machine-readable output: JSON for one-shot commands, newline-delimited
    /// JSON events (schema-versioned) for `stream` and `run`.
    #[arg(long, global = true)]
    json: bool,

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
    /// ~/Library/Application Support/earwig/ca).
    #[arg(long, value_name = "DIR")]
    ca_dir: Option<std::path::PathBuf>,
}

#[derive(Subcommand)]
enum ProxyAction {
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
        /// ~/Library/Application Support/earwig/ca).
        #[arg(long, value_name = "DIR")]
        ca_dir: Option<std::path::PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ShellArg {
    Zsh,
    Bash,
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
    Gui,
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
    Install {
        /// Print the script that would run as root, and do nothing.
        /// `earwig install --dry-run | sudo sh` runs it yourself.
        #[arg(long)]
        dry_run: bool,
        /// Report what is installed and whether capture works; no sudo.
        #[arg(long, conflicts_with = "dry_run")]
        status: bool,
        /// Install for this user instead of yourself.
        #[arg(long, value_name = "NAME")]
        user: Option<String>,
    },
    /// Undo `earwig install`.
    Uninstall {
        /// Print the script that would run as root, and do nothing.
        #[arg(long)]
        dry_run: bool,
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
    /// Open the window with an exported session.
    Open { file: String },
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
    /// Print shell code that lets a shell follow the shared proxy, for
    /// `eval` in your rc file: `eval "$(earwig shell-init zsh)"` in
    /// ~/.zshrc. It defines `earwig-proxy on|off|status` (off by default
    /// in every shell) and a prompt hook. Changes no file itself.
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
    /// Run the shared HTTPS-decrypting proxy on 127.0.0.1 and stream what
    /// goes through it. Shells set up with `earwig shell-init` follow it
    /// after `earwig-proxy on`; other programs can be started with the
    /// variables it prints. One runs at a time (`--status`, `--stop`).
    /// `earwig proxy ca ...` manages the local CA.
    Proxy {
        #[command(subcommand)]
        action: Option<ProxyAction>,
        /// Say whether a shared proxy runs (and where); exit 0 if it does,
        /// 1 if not. Changes nothing.
        #[arg(long, conflicts_with_all = ["stop", "port", "passthrough", "duration", "reveal_secrets"])]
        status: bool,
        /// Stop the shared proxy run by another `earwig proxy` (after
        /// checking that it is one), or remove a stale state file. A proxy
        /// the window runs is turned off in the window.
        #[arg(long, conflicts_with_all = ["port", "passthrough", "duration", "reveal_secrets"])]
        stop: bool,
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
    let cli = Cli::parse();
    let code = match cli.command {
        None | Some(Cmd::Gui) => app::run(None),
        Some(Cmd::Open { file }) => app::run(Some(file)),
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
            user,
        }) => cli::install(dry_run, status, user.as_deref(), cli.json),
        Some(Cmd::Uninstall { dry_run }) => cli::uninstall(dry_run, cli.json),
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
        Some(Cmd::ShellInit { shell, default_on }) => cli::shell_init(
            match shell {
                ShellArg::Zsh => earwig_core::proxy::shell::Shell::Zsh,
                ShellArg::Bash => earwig_core::proxy::shell::Shell::Bash,
            },
            default_on,
            cli.json,
        ),
        Some(Cmd::Proxy {
            action: None,
            status: true,
            ..
        }) => cli::proxy_status(cli.json),
        Some(Cmd::Proxy {
            action: None,
            stop: true,
            ..
        }) => cli::proxy_stop(cli.json),
        Some(Cmd::Proxy {
            action: None,
            port,
            passthrough,
            duration,
            reveal_secrets,
            ca_dir,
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
            cli.json,
        ),
    };
    std::process::exit(code);
}
