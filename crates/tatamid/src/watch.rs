//! Config hot reload. A debounced watcher on the config file's directory
//! (editors replace the file, so watching the path itself loses it after
//! the first save) posts `ReloadConfig`; the main thread re-reads and swaps
//! the keymap. The watcher handle must be kept alive by the caller.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, SystemTime};

use notify_debouncer_mini::{
    DebounceEventResult, Debouncer, new_debouncer, notify::RecommendedWatcher,
    notify::RecursiveMode,
};

use crate::MainMsg;
use crate::ipc::Waker;

pub struct ConfigWatcher {
    _debouncer: Debouncer<RecommendedWatcher>,
}

pub fn start(config_path: &Path, tx: Sender<MainMsg>, wake: Waker) -> Option<ConfigWatcher> {
    let dir = config_path.parent()?.to_path_buf();
    // Watch the directory even before a config exists, so the first file
    // the user writes is picked up without `tatami reload-config`.
    if let Err(e) = tatami_protocol::private::create_dir(&dir) {
        tracing::warn!("config dir {}: {e}; hot reload off", dir.display());
        return None;
    }
    let file_name = config_path.file_name()?.to_os_string();
    let keymaps_dir = dir.join("keymaps");
    let (config, keymaps) = (config_path.to_path_buf(), keymaps_dir.clone());
    let mut seen = stamp(&config, &keymaps);
    let mut debouncer = new_debouncer(
        Duration::from_millis(150),
        move |res: DebounceEventResult| {
            let Ok(events) = res else { return };
            let relevant = events.iter().any(|e| {
                e.path.file_name() == Some(file_name.as_os_str())
                    || e.path.starts_with(&keymaps_dir)
            });
            if !relevant {
                return;
            }
            // inotify also reports a file being opened and read, which is
            // what a reload does: without this check one reload on Linux
            // set off the next, for ever.
            let now = stamp(&config, &keymaps);
            if now != std::mem::replace(&mut seen, now.clone())
                && tx.send(MainMsg::ReloadConfig).is_ok()
            {
                wake();
            }
        },
    )
    .ok()?;
    debouncer
        .watcher()
        .watch(&dir, RecursiveMode::Recursive)
        .ok()?;
    Some(ConfigWatcher {
        _debouncer: debouncer,
    })
}

/// What the config file and the keymaps beside it look like from the
/// outside: enough to tell a write from a read.
type Stamp = Vec<(PathBuf, Option<SystemTime>, u64)>;

fn stamp(config: &Path, keymaps: &Path) -> Stamp {
    let mut paths = vec![config.to_path_buf()];
    if let Ok(dir) = std::fs::read_dir(keymaps) {
        paths.extend(dir.flatten().map(|e| e.path()));
    }
    paths.sort();
    paths
        .into_iter()
        .filter_map(|p| {
            let m = std::fs::metadata(&p).ok()?;
            Some((p, m.modified().ok(), m.len()))
        })
        .collect()
}
