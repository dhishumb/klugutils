use auto_launch::AutoLaunchBuilder;

pub fn apply(enabled: bool) {
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("hoarder: autostart: current_exe failed");
        return;
    };
    let path = exe.to_string_lossy().to_string();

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
    }
}

pub fn sync_on_startup() {
    let want = crate::config::get().autostart;
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let path = exe.to_string_lossy().to_string();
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
    }
}
