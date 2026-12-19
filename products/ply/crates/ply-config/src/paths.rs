//! Where ply keeps its files. One answer for every binary (ply, plyd,
//! ply-ai), so they can't disagree about which folder is ply's.
//!
//! Ply's folder is `~/.klugutils/data/ply` (`$KLUG_HOME/data/ply`), whether
//! or not it exists yet; [`klug_paths`] holds that rule for every klugutils
//! product. `~/.ply`, the folder before the move, is never looked at to
//! decide where the files are: a machine whose files were never moved gets
//! one line saying so ([`unmigrated`]). The variables that move a piece of
//! it still come first, exactly as before:
//!
//! - the state (`state.db`, its recovery files): `PLY_STATE_DIR`, then
//!   `$XDG_DATA_HOME/ply`, then ply's folder ([`state_dir`]);
//! - `config.toml`: `PLY_CONFIG`, then `$XDG_CONFIG_HOME/ply`, then ply's
//!   folder ([`config_path`]);
//! - the socket: `$XDG_RUNTIME_DIR/ply`, then `<ply's folder>/run`
//!   ([`run_dir`]);
//! - everything else (`shell/`, `run/` hand-offs, `last_session`,
//!   `ai_history/`, `checkpoints/`): ply's folder ([`home`]).
//!
//! After a migrate `~/.ply` is a symlink to the new folder, for shells
//! started before it that still hold `~/.ply` paths. Nothing here ever
//! creates `~/.ply`.
//!
//! Each function has an `_in` twin taking a [`klug_paths::Env`], so tests
//! inject the environment instead of reading the real one.

use std::path::PathBuf;

use klug_paths::{Env, Product, System};

/// Ply's folder: `~/.klugutils/data/ply` (or `$KLUG_HOME/data/ply`),
/// whether or not it exists yet. `None` with neither variable.
pub fn home() -> Option<PathBuf> {
    home_in(&System)
}

/// [`home`] with the environment given.
pub fn home_in(env: &dyn Env) -> Option<PathBuf> {
    klug_paths::data_dir_in(env, Product::Ply)
}

/// `~/.ply` (or `$XDG_DATA_HOME/ply`), when it still holds ply's files and
/// `~/.klugutils/data/ply` does not exist: the move never happened here.
/// `None` when `PLY_STATE_DIR` or `XDG_DATA_HOME` puts the state elsewhere
/// (the old folder may be that state, in use).
pub fn unmigrated() -> Option<PathBuf> {
    unmigrated_in(&System)
}

/// [`unmigrated`] with the environment given.
pub fn unmigrated_in(env: &dyn Env) -> Option<PathBuf> {
    if env.var_os("PLY_STATE_DIR").is_some() || env.var_os("XDG_DATA_HOME").is_some() {
        return None;
    }
    klug_paths::unmigrated_in(env, Product::Ply)
}

/// The one line ply and plyd print at start when [`unmigrated`] names a
/// folder. They carry on with the new, empty folder; nothing is moved.
pub fn unmigrated_line() -> Option<String> {
    unmigrated().map(|old| unmigrated_line_for(&old))
}

fn unmigrated_line_for(old: &std::path::Path) -> String {
    format!(
        "ply: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
        old.display()
    )
}

/// `std::env::var` semantics: set and valid UTF-8 (empty counts).
fn var(env: &dyn Env, key: &str) -> Option<String> {
    env.var_os(key)?.into_string().ok()
}

fn user(env: &dyn Env) -> String {
    var(env, "USER").unwrap_or_else(|| "anon".into())
}

/// Where the encrypted state lives: `PLY_STATE_DIR`, else
/// `$XDG_DATA_HOME/ply`, else ply's folder ([`home`]), else
/// `/tmp/ply-$USER-state`.
pub fn state_dir() -> PathBuf {
    state_dir_in(&System)
}

/// [`state_dir`] with the environment given.
pub fn state_dir_in(env: &dyn Env) -> PathBuf {
    if let Some(dir) = var(env, "PLY_STATE_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = var(env, "XDG_DATA_HOME") {
        return PathBuf::from(dir).join("ply");
    }
    // With the two above unset, ply's folder: [`home`].
    home_in(env).unwrap_or_else(|| PathBuf::from("/tmp").join(format!("ply-{}-state", user(env))))
}

/// The folder holding plyd's socket: `$XDG_RUNTIME_DIR/ply`, else
/// `<ply's folder>/run`, else `/tmp/ply-$USER`.
pub fn run_dir() -> PathBuf {
    run_dir_in(&System)
}

/// [`run_dir`] with the environment given.
pub fn run_dir_in(env: &dyn Env) -> PathBuf {
    klug_paths::run_dir_in(env, Product::Ply)
        .unwrap_or_else(|| PathBuf::from("/tmp").join(format!("ply-{}", user(env))))
}

/// plyd's socket, `<run_dir>/sock`.
pub fn socket_path() -> PathBuf {
    socket_path_in(&System)
}

/// [`socket_path`] with the environment given.
pub fn socket_path_in(env: &dyn Env) -> PathBuf {
    run_dir_in(env).join("sock")
}

/// The running plyd's release, `<run_dir>/version`, beside the socket:
/// `"<version> <protocol>\n"`, written by plyd at start and after each
/// hot-swap and removed when it stops. `ply __bridge` reads it to learn
/// the daemon's release without saying `Hello`, which makes a daemon of
/// another release step aside.
pub fn version_path() -> PathBuf {
    version_path_in(&System)
}

/// [`version_path`] with the environment given.
pub fn version_path_in(env: &dyn Env) -> PathBuf {
    run_dir_in(env).join("version")
}

/// The config file: `PLY_CONFIG`, else `$XDG_CONFIG_HOME/ply/config.toml`,
/// else `<ply's folder>/config.toml`, else `/tmp/ply-$USER-config.toml`.
pub fn config_path() -> PathBuf {
    config_path_in(&System)
}

/// [`config_path`] with the environment given.
pub fn config_path_in(env: &dyn Env) -> PathBuf {
    if let Some(p) = var(env, "PLY_CONFIG") {
        return PathBuf::from(p);
    }
    if let Some(dir) = var(env, "XDG_CONFIG_HOME") {
        return PathBuf::from(dir).join("ply").join("config.toml");
    }
    match home_in(env) {
        Some(home) => home.join("config.toml"),
        None => PathBuf::from("/tmp").join(format!("ply-{}-config.toml", user(env))),
    }
}

/// A file or folder in ply's folder (`run/keymap.txt`, `last_session`),
/// or under `/tmp` when there is no home.
pub fn in_home(rel: &str) -> PathBuf {
    home()
        .unwrap_or_else(|| PathBuf::from("/tmp").join(".ply"))
        .join(rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use klug_paths::MapEnv;

    fn scratch() -> (tempfile::TempDir, MapEnv) {
        let t = tempfile::tempdir().unwrap();
        let env = MapEnv::new().with_var("HOME", t.path());
        (t, env)
    }

    #[test]
    fn everything_is_in_the_new_folder_before_it_exists() {
        let (t, env) = scratch();
        let new = t.path().join(".klugutils/data/ply");
        assert_eq!(home_in(&env), Some(new.clone()));
        assert_eq!(state_dir_in(&env), new);
        assert_eq!(socket_path_in(&env), new.join("run/sock"));
        assert_eq!(config_path_in(&env), new.join("config.toml"));
        assert_eq!(unmigrated_in(&env), None);
    }

    #[test]
    fn an_unmoved_dot_ply_is_named_but_never_used() {
        let (t, env) = scratch();
        let old = t.path().join(".ply");
        std::fs::create_dir_all(&old).unwrap();
        let new = t.path().join(".klugutils/data/ply");
        assert_eq!(home_in(&env), Some(new.clone()));
        assert_eq!(state_dir_in(&env), new);
        assert_eq!(socket_path_in(&env), new.join("run/sock"));
        assert_eq!(config_path_in(&env), new.join("config.toml"));
        assert_eq!(unmigrated_in(&env), Some(old.clone()));
        assert_eq!(
            unmigrated_line_for(&old),
            format!(
                "ply: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
                old.display()
            )
        );
        // An override puts the state elsewhere: nothing to say.
        assert_eq!(
            unmigrated_in(&env.clone().with_var("PLY_STATE_DIR", "/s")),
            None
        );
        assert_eq!(
            unmigrated_in(&env.clone().with_var("XDG_DATA_HOME", "/d")),
            None
        );
        // Both there: the new one, and nothing to say.
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(state_dir_in(&env), new);
        assert_eq!(unmigrated_in(&env), None);
    }

    #[test]
    fn after_a_migrate_everything_is_in_the_new_folder() {
        let (t, env) = scratch();
        let new = t.path().join(".klugutils/data/ply");
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(home_in(&env), Some(new.clone()));
        assert_eq!(state_dir_in(&env), new);
        assert_eq!(socket_path_in(&env), new.join("run/sock"));
        assert_eq!(config_path_in(&env), new.join("config.toml"));
        // `KLUG_HOME` moves the root, made or not.
        let root = t.path().join("k");
        let env = env.with_var("KLUG_HOME", &root);
        assert_eq!(home_in(&env), Some(root.join("data/ply")));
    }

    #[test]
    fn the_compatibility_symlink_does_not_hide_the_new_folder() {
        // `--migrate` leaves `~/.ply` pointing at the new folder; the new
        // folder is still the answer, never the link.
        let (t, env) = scratch();
        let new = t.path().join(".klugutils/data/ply");
        std::fs::create_dir_all(&new).unwrap();
        std::os::unix::fs::symlink(&new, t.path().join(".ply")).unwrap();
        assert_eq!(home_in(&env), Some(new.clone()));
        assert_eq!(state_dir_in(&env), new);
    }

    #[test]
    fn the_override_variables_still_win() {
        let (t, env) = scratch();
        std::fs::create_dir_all(t.path().join(".klugutils/data/ply")).unwrap();
        let env = env
            .with_var("PLY_STATE_DIR", "/s")
            .with_var("XDG_RUNTIME_DIR", "/r")
            .with_var("PLY_CONFIG", "/c.toml");
        assert_eq!(state_dir_in(&env), PathBuf::from("/s"));
        assert_eq!(socket_path_in(&env), PathBuf::from("/r/ply/sock"));
        assert_eq!(config_path_in(&env), PathBuf::from("/c.toml"));
        // XDG_DATA_HOME moves only the state, as before: the rest of ply's
        // folder stays in the new folder.
        let (fresh, env) = scratch();
        let env = env
            .with_var("XDG_DATA_HOME", "/d")
            .with_var("XDG_CONFIG_HOME", "/x");
        assert_eq!(state_dir_in(&env), PathBuf::from("/d/ply"));
        assert_eq!(config_path_in(&env), PathBuf::from("/x/ply/config.toml"));
        assert_eq!(
            home_in(&env),
            Some(fresh.path().join(".klugutils/data/ply"))
        );
        // And the variables still win once the new folder exists.
        std::fs::create_dir_all(fresh.path().join(".klugutils/data/ply")).unwrap();
        assert_eq!(state_dir_in(&env), PathBuf::from("/d/ply"));
        assert_eq!(config_path_in(&env), PathBuf::from("/x/ply/config.toml"));
    }

    #[test]
    fn no_home_falls_back_to_tmp_as_before() {
        let env = MapEnv::new().with_var("USER", "u");
        assert_eq!(home_in(&env), None);
        assert_eq!(state_dir_in(&env), PathBuf::from("/tmp/ply-u-state"));
        assert_eq!(socket_path_in(&env), PathBuf::from("/tmp/ply-u/sock"));
        assert_eq!(
            config_path_in(&env),
            PathBuf::from("/tmp/ply-u-config.toml")
        );
    }
}
