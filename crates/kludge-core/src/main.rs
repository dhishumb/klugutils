mod agents;
mod app;
mod chat;
mod config;
mod editor;
mod git;
mod keymaps;
mod lsp;
mod process_view;
mod rules;
mod runtime;
mod store;
mod sysmon;
mod tabs;
mod term;

use std::sync::Arc;

use app::App;
use config::Config;
use lsp::LspManager;
use ratatui_image::picker::Picker;
use runtime::Runtime;
use store::Store;

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    install_panic_hook();
    let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
    let runtime = Runtime::spawn();
    let lsp = Arc::new(LspManager::new(runtime.handle().clone()));
    let store = match Store::open() {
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
    };
    let (config, config_warning) = Config::load_or_default();
    let (keymap, keymap_warnings) = keymaps::load();
    let config = Arc::new(config);
    let mut app = App::new(
        picker,
        lsp,
        store,
        runtime.handle().clone(),
        config,
        config_warning,
        keymap,
        keymap_warnings,
    );
    ratatui::run(|terminal| app.run(terminal))?;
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
