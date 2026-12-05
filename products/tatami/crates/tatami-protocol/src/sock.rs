//! Where the daemon listens. `$TATAMI_SOCK`, else
//! `$XDG_RUNTIME_DIR/tatami/sock`, else `~/.klugutils/data/tatami/run/sock`
//! (whether or not it exists), else, with no home, `/tmp/tatami-$USER/sock`. Everything after `TATAMI_SOCK` is klug-paths'
//! `tatami_run_dir`, the rule Pluck uses to find this socket too. The
//! directory is owner-only; the daemon chmods the socket to 0600 after bind
//! and checks the peer uid, because the socket grants control of every
//! window.

use std::path::PathBuf;

use klug_paths::Env;

pub fn socket_dir() -> PathBuf {
    socket_dir_in(&klug_paths::System)
}

/// [`socket_dir`] with the environment given.
pub fn socket_dir_in(env: &dyn Env) -> PathBuf {
    if let Some(dir) = klug_paths::tatami_run_dir_in(env) {
        return dir;
    }
    let user = env.var_os("USER").and_then(|u| u.into_string().ok());
    PathBuf::from("/tmp").join(format!("tatami-{}", user.as_deref().unwrap_or("anon")))
}

pub fn socket_path() -> PathBuf {
    socket_path_in(&klug_paths::System)
}

/// [`socket_path`] with the environment given.
pub fn socket_path_in(env: &dyn Env) -> PathBuf {
    if let Some(p) = env.var_os("TATAMI_SOCK") {
        return PathBuf::from(p);
    }
    socket_dir_in(env).join("sock")
}

#[cfg(test)]
mod tests {
    use super::*;
    use klug_paths::MapEnv;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tatami-sock-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_socket_moves_with_the_data_folder() {
        let home = scratch("move");
        let env = MapEnv::new().with_var("HOME", &home);
        let new = home.join(".klugutils/data/tatami");
        // Not migrated (the old run folder there): still data/tatami.
        std::fs::create_dir_all(home.join(".tatami/run")).unwrap();
        assert_eq!(socket_path_in(&env), new.join("run/sock"));
        // Migrated: inside data/tatami.
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(socket_path_in(&env), new.join("run/sock"));
        // KLUG_HOME moves the root, made or not.
        let root = home.join("kh");
        let moved = env.clone().with_var("KLUG_HOME", &root);
        assert_eq!(socket_path_in(&moved), root.join("data/tatami/run/sock"));
        // The overrides still win, in today's order.
        let xdg = env.with_var("XDG_RUNTIME_DIR", "/run/u");
        assert_eq!(socket_path_in(&xdg), PathBuf::from("/run/u/tatami/sock"));
        let named = xdg.with_var("TATAMI_SOCK", "/x/s");
        assert_eq!(socket_path_in(&named), PathBuf::from("/x/s"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn no_home_falls_back_to_tmp() {
        let env = MapEnv::new().with_var("USER", "pat");
        assert_eq!(socket_path_in(&env), PathBuf::from("/tmp/tatami-pat/sock"));
        assert_eq!(
            socket_path_in(&MapEnv::new()),
            PathBuf::from("/tmp/tatami-anon/sock")
        );
    }
}
