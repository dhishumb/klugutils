use auto_launch::AutoLaunchBuilder;

/// What to register as the login item. When running out of `Hoarder.app`
/// that's the bundle itself (so LaunchServices honours `LSUIElement` and
/// the item shows up as "Hoarder" in System Settings → Login Items), else
/// the bare executable.
fn launch_path() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    #[cfg(target_os = "macos")]
    {
        // …/Hoarder.app/Contents/MacOS/hoarder → …/Hoarder.app
        if let Some(app) = exe.ancestors().nth(3)
            && app.extension().is_some_and(|x| x == "app")
        {
            return Some(app.to_string_lossy().to_string());
        }
    }
    Some(exe.to_string_lossy().to_string())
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
    } else if want && cfg.autostart_path != path {
        eprintln!(
            "hoarder: autostart path changed ({:?} → {path:?}); re-registering",
            cfg.autostart_path
        );
        let _ = auto.disable();
        apply(true);
    }
}
