mod app;
mod chat;
mod keymaps;
mod process_view;
mod rules;
mod runtime;
mod sysmon;
mod term;

use std::sync::Arc;

use app::App;
use kludge_config::Config;
use kludge_lsp::LspManager;
use kludge_storage::{KvStore, LanceStore, SledStore};
use ratatui_image::picker::Picker;
use runtime::Runtime;

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    install_panic_hook();

    // One-shot subcommands run before the TUI starts.
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("migrate-sled") => {
            let runtime = Runtime::spawn();
            return run_migrate_sled(runtime.handle().clone(), &args[1..]);
        }
        Some("--help") | Some("-h") => {
            print_help();
            return Ok(());
        }
        _ => {}
    }

    let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
    let runtime = Runtime::spawn();
    let lsp = Arc::new(LspManager::new(runtime.handle().clone()));

    let kv: Arc<dyn KvStore> = match select_backend() {
        Backend::Lance => {
            let lance = LanceStore::open_default(runtime.handle().clone())
                .map_err(|e| color_eyre::eyre::eyre!("lance open: {e}"))?;
            Arc::new(lance)
        }
        Backend::Sled => match SledStore::open() {
            Ok(s) => Arc::new(s),
            Err(e) => {
                if is_lock_error(&e) {
                    eprintln!(
                        "kludge: another kludge process is holding the sled lock at \
                         ~/.kludge/db/db.\n\
                         \n\
                         Recover with:    pkill kludge\n\
                         Then re-run:     cargo run\n\
                         \n\
                         (This usually happens after `!` to a shell when the \
                         terminal got closed before the shell exited cleanly.)"
                    );
                    std::process::exit(1);
                }
                return Err(e.into());
            }
        },
    };

    let (config, config_warning) = Config::load_or_default();
    let (keymap, keymap_warnings) = keymaps::load();
    let config = Arc::new(config);
    let mut app = App::new(
        picker,
        lsp,
        kv,
        runtime.handle().clone(),
        config,
        config_warning,
        keymap,
        keymap_warnings,
    );
    ratatui::run(|terminal| app.run(terminal))?;
    Ok(())
}

enum Backend {
    Sled,
    Lance,
}

/// Backend selection: `KLUDGE_BACKEND=lance` opts in to LanceDB,
/// anything else (including unset) keeps the legacy sled backend.
/// Default flips to lance in the cutover commit at the end of Phase
/// 2 — for now sled is still authoritative.
fn select_backend() -> Backend {
    match std::env::var("KLUDGE_BACKEND")
        .ok()
        .as_deref()
    {
        Some("lance") => Backend::Lance,
        _ => Backend::Sled,
    }
}

fn print_help() {
    eprintln!(
        "kludge — terminal workbench\n\
         \n\
         USAGE:\n  \
             kludge                        Launch the TUI.\n  \
             kludge migrate-sled [opts]    Copy data from sled → LanceDB.\n  \
             kludge --help                 Show this help.\n\
         \n\
         migrate-sled options:\n  \
             --from <path>     Sled directory       (default: ~/.kludge/db)\n  \
             --to   <path>     LanceDB directory    (default: ~/.kludge/lance)\n  \
             --dry-run         Report tree counts, don't write.\n  \
             --yes             Skip the interactive confirmation prompt.\n\
         \n\
         Backend selection:\n  \
             KLUDGE_BACKEND=lance kludge   Run the TUI against LanceDB.\n  \
                                           (Default backend is sled.)"
    );
}

fn run_migrate_sled(
    rt: tokio::runtime::Handle,
    args: &[String],
) -> color_eyre::Result<()> {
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
    let to = to.unwrap_or_else(|| home.join(".kludge").join("lance"));

    eprintln!("migrate-sled: from {} → to {}", from.display(), to.display());
    if dry_run {
        eprintln!("(dry run — no writes will happen)");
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
        eprintln!("  · {t:<40} {n} keys");
        total_keys += n;
    }
    eprintln!("→ {} tables · {total_keys} total keys", tables.len());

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

    let lance = LanceStore::open(to.clone(), rt)
        .map_err(|e| color_eyre::eyre::eyre!("open lance: {e}"))?;
    let mut copied = 0usize;
    for t in &tables {
        let rows = sled
            .iter(t, 0, usize::MAX)
            .map_err(|e| color_eyre::eyre::eyre!("iter {t}: {e}"))?;
        for (k, v) in &rows {
            lance
                .put(t, k, v)
                .map_err(|e| color_eyre::eyre::eyre!("put {t}: {e}"))?;
            copied += 1;
        }
        eprintln!("  · {t}: {} keys", rows.len());
    }
    eprintln!("done — {copied} rows copied into {}", to.display());
    Ok(())
}

/// Sled returns IO errors via `sled::Error::Io`. Code 35 on macOS / 11 on
/// Linux is `EAGAIN` / `EWOULDBLOCK`, which sled emits when another process
/// holds the lock on the database directory.
fn is_lock_error(err: &sled::Error) -> bool {
    if let sled::Error::Io(io) = err
        && io.kind() == std::io::ErrorKind::WouldBlock
    {
        return true;
    }
    err.to_string().contains("could not acquire lock")
}

/// Restore the terminal on panic so the user isn't left with a broken
/// alt-screen / raw-mode tty. Always called *before* the panic message
/// is printed, so the message lands on a sane terminal.
fn install_panic_hook() {
    let original = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = crossterm::terminal::disable_raw_mode();
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::terminal::LeaveAlternateScreen
        );
        original(info);
    }));
}
