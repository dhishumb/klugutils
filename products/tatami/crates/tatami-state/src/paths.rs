//! `$TATAMI_STATE_DIR`, else `~/.klugutils/data/tatami/state` once that
//! folder exists, else `$XDG_STATE_HOME/tatami`, else
//! `~/.local/state/tatami` (klug-paths' `tatami_state_dir`).

use std::path::PathBuf;

use klug_paths::Env;

pub fn state_dir() -> PathBuf {
    state_dir_in(&klug_paths::System)
}

/// [`state_dir`] with the environment given.
pub fn state_dir_in(env: &dyn Env) -> PathBuf {
    if let Some(d) = env.var_os("TATAMI_STATE_DIR") {
        return PathBuf::from(d);
    }
    klug_paths::tatami_state_dir_in(env).unwrap_or_else(|| PathBuf::from("/tmp/tatami-state"))
}

pub fn state_path() -> PathBuf {
    state_dir().join("state.json")
}

pub fn profiles_dir() -> PathBuf {
    state_dir().join("profiles")
}

/// Where profiles lived when they were called checkpoints; the daemon
/// renames it once.
pub fn legacy_checkpoints_dir() -> PathBuf {
    state_dir().join("checkpoints")
}

/// One layout per set of monitors (`desk::desk_id_of`).
pub fn desks_dir() -> PathBuf {
    state_dir().join("desks")
}

/// Where the launchd agent sends the daemon's output (`tatami service`).
pub fn log_path() -> PathBuf {
    state_dir().join("log").join("tatamid.log")
}

/// `None` for anything but a desk id (16 hex digits), so a request can
/// never name a file outside the directory.
pub fn desk_path(id: &str) -> Option<PathBuf> {
    (id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| desks_dir().join(format!("{id}.json")))
}

/// Profile names are plain file stems; anything with a separator or a
/// leading dot is refused so a name can never escape the directory. The
/// one exception is an automatic profile, `auto/<stem>` (`auto.rs`),
/// whose stem obeys the same rule.
pub fn profile_path(name: &str) -> Option<PathBuf> {
    let plain = |n: &str| !n.is_empty() && !n.starts_with('.') && !n.contains(['/', '\\']);
    let rel = match name.split_once('/') {
        Some((dir, stem)) if dir == crate::auto::AUTO_DIR && plain(stem) => name,
        Some(_) => return None,
        None if plain(name) => name,
        None => return None,
    };
    Some(profiles_dir().join(format!("{rel}.json")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use klug_paths::MapEnv;

    #[test]
    fn profile_names_stay_in_their_folder_and_auto_has_one_of_its_own() {
        let dir = profiles_dir();
        assert_eq!(profile_path("work"), Some(dir.join("work.json")));
        assert_eq!(
            profile_path("auto/2026-12-04-2015"),
            Some(dir.join("auto").join("2026-12-04-2015.json"))
        );
        for bad in [
            "", ".x", "a/b", "auto/", "auto/.x", "auto/a/b", "../x", "a\\b",
        ] {
            assert_eq!(profile_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_state_dir_moves_with_the_data_folder() {
        let home = std::env::temp_dir().join(format!("tatami-state-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let env = MapEnv::new().with_var("HOME", &home);
        assert_eq!(state_dir_in(&env), home.join(".local/state/tatami"));
        let xdg = env.clone().with_var("XDG_STATE_HOME", "/xdg");
        assert_eq!(state_dir_in(&xdg), PathBuf::from("/xdg/tatami"));
        // Migrated: the new folder, whatever XDG_STATE_HOME says (the
        // migrate moved that folder in).
        let new = home.join(".klugutils/data/tatami");
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(state_dir_in(&env), new.join("state"));
        assert_eq!(state_dir_in(&xdg), new.join("state"));
        // TATAMI_STATE_DIR still wins.
        let named = xdg.with_var("TATAMI_STATE_DIR", "/s");
        assert_eq!(state_dir_in(&named), PathBuf::from("/s"));
        // No home at all.
        assert_eq!(
            state_dir_in(&MapEnv::new()),
            PathBuf::from("/tmp/tatami-state")
        );
        let _ = std::fs::remove_dir_all(home);
    }
}
