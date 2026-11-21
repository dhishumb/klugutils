//! Where ply keeps its files. One answer for every binary (ply, plyd,
//! ply-ai), so they can't disagree about which folder is ply's.
//!
//! Ply's folder is `~/.klugutils/data/ply` once that exists (`klug migrate`
//! renamed `~/.ply` there), else `~/.ply` as before; [`klug_paths`] holds
//! that rule for every klugutils product. The variables that move a piece
//! of it today still come first, exactly as before:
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
//! creates `~/.ply` once the new folder exists.
//!
//! Each function has an `_in` twin taking a [`klug_paths::Env`], so tests
//! inject the environment instead of reading the real one.

use std::path::PathBuf;

use klug_paths::{Env, Product, System};

/// Ply's folder: `~/.klugutils/data/ply` (or `$KLUG_HOME/data/ply`) when
/// it is a folder, else `$HOME/.ply`. `None` with neither.
pub fn home() -> Option<PathBuf> {
    home_in(&System)
}

/// [`home`] with the environment given.
pub fn home_in(env: &dyn Env) -> Option<PathBuf> {
    if let Some(new) = migrated_in(env) {
        return Some(new);
    }
    env.var_os("HOME").map(|h| PathBuf::from(h).join(".ply"))
}

/// The new folder, when it exists.
fn migrated_in(env: &dyn Env) -> Option<PathBuf> {
    klug_paths::new_dir_in(env, Product::Ply).filter(|d| d.is_dir())
}

/// Whether ply's files have moved to `~/.klugutils/data/ply`.
pub fn is_migrated() -> bool {
    migrated_in(&System).is_some()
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
    // With the two above unset, klug-paths' answer is the new folder when
    // it exists, else `$HOME/.ply`: [`home`].
    klug_paths::data_dir_in(env, Product::Ply)
        .unwrap_or_else(|| PathBuf::from("/tmp").join(format!("ply-{}-state", user(env))))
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
    fn before_a_migrate_everything_is_in_dot_ply() {
        let (t, env) = scratch();
        let ply = t.path().join(".ply");
        assert_eq!(home_in(&env), Some(ply.clone()));
        assert_eq!(state_dir_in(&env), ply);
        assert_eq!(socket_path_in(&env), ply.join("run/sock"));
        assert_eq!(config_path_in(&env), ply.join("config.toml"));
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
        // `KLUG_HOME` moves the root.
        let root = t.path().join("k");
        std::fs::create_dir_all(root.join("data/ply")).unwrap();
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
        // folder stays where it is, ~/.ply before a migrate.
        let (fresh, env) = scratch();
        let env = env
            .with_var("XDG_DATA_HOME", "/d")
            .with_var("XDG_CONFIG_HOME", "/x");
        assert_eq!(state_dir_in(&env), PathBuf::from("/d/ply"));
        assert_eq!(config_path_in(&env), PathBuf::from("/x/ply/config.toml"));
        assert_eq!(home_in(&env), Some(fresh.path().join(".ply")));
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
