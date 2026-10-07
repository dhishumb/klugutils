use auto_launch::AutoLaunchBuilder;

/// What to register as the login item: the executable itself. auto-launch
/// writes a LaunchAgent plist on macOS and launchd execs the path
/// directly, so it must be the binary, not the `.app` directory. Running
/// the binary inside a bundle still honours the bundle's `Info.plist`
/// (`LSUIElement`), because NSBundle.mainBundle resolves from the
/// executable path.
fn launch_path() -> Option<String> {
    Some(std::env::current_exe().ok()?.to_string_lossy().to_string())
}

pub fn apply(enabled: bool) {
    let Some(path) = launch_path() else {
        eprintln!("hoarder: autostart: current_exe failed");
        return;
    };

    let auto = match AutoLaunchBuilder::new()
        .set_app_name("Hoarder")
        .set_app_path(&path)
        .build()
    {
        Ok(a) => a,
        Err(e) => {
            eprintln!("hoarder: autostart build failed: {e}");
            return;
        }
    };

    let result = if enabled {
        auto.enable()
    } else {
        auto.disable()
    };
    if let Err(e) = result {
        eprintln!(
            "hoarder: autostart {} failed: {e}",
            if enabled { "enable" } else { "disable" }
        );
    } else {
        eprintln!(
            "hoarder: autostart {} → ok ({path})",
            if enabled { "enabled" } else { "disabled" }
        );
        crate::config::update(|c| {
            c.autostart_path = if enabled { path.clone() } else { String::new() };
        });
    }
}

/// Reconcile the OS login item with `config.autostart` on every launch.
///
/// Also re-registers when the binary has moved since the item was created
/// (e.g. the 1.0.x `~/.cargo/bin/hoarder` → `/Applications/Hoarder.app`
/// after `scripts/install.sh`). Without this the stale item points at a
/// path that no longer exists and autostart silently stops working.
pub fn sync_on_startup() {
    let cfg = crate::config::get();
    let want = cfg.autostart;
    let Some(path) = launch_path() else {
        return;
    };
    let Ok(auto) = AutoLaunchBuilder::new()
        .set_app_name("Hoarder")
        .set_app_path(&path)
        .build()
    else {
        return;
    };
    let actual = auto.is_enabled().unwrap_or(false);
    if want != actual {
        apply(want);
        return;
    }
    if !want || cfg.autostart_path == path {
        return;
    }
    // The login item points somewhere else. Only follow the move when the
    // old target is gone (1.0.x ~/.cargo/bin/hoarder removed by the
    // installer, a renamed .app, …). If the old path still exists, this is
    // just a second copy being run — a `cargo run` dev build, the loose
    // ~/.local/bin binary — and it must not hijack the login item.
    // `is_file`, not `exists`: a recorded directory (1.2.0 briefly registered
    // the .app bundle, which launchd can't exec) counts as stale.
    let old_exists = !cfg.autostart_path.is_empty()
        && std::path::Path::new(&cfg.autostart_path).is_file();
    if old_exists {
        return;
    }
    eprintln!(
        "hoarder: autostart target {:?} is gone; re-registering as {path:?}",
        cfg.autostart_path
    );
    let _ = auto.disable();
    apply(true);
}
