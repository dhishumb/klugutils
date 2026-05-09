mod agents;
mod app;
mod chat;
mod config;
mod editor;
mod git;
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
    let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
    let runtime = Runtime::spawn();
    let lsp = Arc::new(LspManager::new(runtime.handle().clone()));
    let store = Arc::new(Store::open()?);
    let (config, config_warning) = Config::load_or_default();
    let config = Arc::new(config);
    let mut app = App::new(
        picker,
        lsp,
        store,
        runtime.handle().clone(),
        config,
        config_warning,
    );
    ratatui::run(|terminal| app.run(terminal))?;
    Ok(())
}
